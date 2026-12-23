//! DMR (ETSI TS 102 361): 4FSK a 4800 símbolos por segundo, dos canales de tiempo de 30 ms.
//!
//! Trabaja sobre el IQ del receptor, no sobre el audio: baja el canal a banda base, lo demodula
//! en FM y busca los sincronismos por correlación. De cada ráfaga saca el código de color, el
//! canal de tiempo y los datos de la llamada (quién habla, a quién y su alias). La voz va
//! comprimida con AMBE+2: la decodifica codecserver, si está configurado.

use super::DigitalMode;
use super::codec::AMBE2_3600;
use super::fec::*;
use super::fsk::{Finder, Signal, Sync, symbols};
use super::voice::{Event, Protocol, end_call, new_call};
use rsdr_core::protocol::CallInfo;

/// Desviación (Hz) de cada unidad: los símbolos son −3, −1, +1 y +3.
const UNIT: f32 = 648.0;
/// Símbolos de sincronismo, en el medio de la ráfaga.
const SYNC: usize = 24;
/// Símbolos de datos a cada lado del sincronismo.
const HALF: f64 = 54.0;
/// Símbolos entre dos ráfagas del mismo canal de tiempo (60 ms).
const PERIOD: f64 = 288.0;
/// Parecido mínimo con el sincronismo (1 = idéntico).
const MIN_MATCH: f32 = 0.88;
/// Sin ráfagas durante este tiempo (s), la llamada se da por terminada.
const TIMEOUT: f64 = 2.0;

/// Quién emite, según su sincronismo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// Repetidor: manda los dos canales de tiempo seguidos.
    Base,
    /// Radio hacia un repetidor, o en directo.
    Mobile,
    /// Radio en directo con canales de tiempo.
    Direct(u8),
}

/// Sincronismos de voz. Los de datos son los mismos con los símbolos cambiados de signo.
const SYNCS: [(Source, u64); 4] = [
    (Source::Base, 0x755F_D7DF_75F7),
    (Source::Mobile, 0x7F7D_5DD5_7DFD),
    (Source::Direct(1), 0x5D57_7F77_57FF),
    (Source::Direct(2), 0x7DFF_D5F5_5D5F),
];

/// Quién manda este sincronismo.
fn source(s: &Sync) -> Source {
    SYNCS[s.pattern].0
}

/// Lo que se va sabiendo de un canal de tiempo.
struct Chain {
    sync: Sync,
    /// Ráfaga de voz que sigue, contada desde el último sincronismo (0 si no hay voz).
    next: u32,
    /// Votos por el canal de tiempo 1 y 2.
    slots: [u32; 2],
    /// Pedazos de la señalización que va dentro de la voz.
    embedded: Vec<bool>,
    /// Ráfagas de voz seguidas que se leyeron bien, y su código de color.
    good: (u32, u8),
    /// Ráfagas de voz seguidas que se leyeron mal.
    bad: u32,
    alias: [Option<[u8; 7]>; 4],
    call: Option<CallInfo>,
    /// Última ráfaga que se entendió.
    seen: f64,
}

impl Chain {
    fn slot(&self) -> Option<u8> {
        match (source(&self.sync), self.slots) {
            (Source::Direct(n), _) => Some(n),
            (_, [0, 0]) => None,
            (_, [a, b]) => Some(if a >= b { 1 } else { 2 }),
        }
    }
}

const LOST: Event = Event::Signal {
    on: false,
    color: None,
};

/// Decodificador de un canal, a partir de la frecuencia instantánea en Hz.
pub struct Dmr {
    signal: Signal,
    finder: Finder,
    rate: f64,
    chains: Vec<Chain>,
    color: Option<u8>,
    /// Color de la última ráfaga y cuántas veces seguidas apareció.
    color_run: (u8, u32),
    color_seen: f64,
    freq: u64,
    now: i64,
}

impl Dmr {
    pub fn new(rate: f64, freq: u64) -> Self {
        Self {
            signal: Signal::new(rate),
            finder: Finder::new(
                SYNCS.iter().map(|s| symbols(s.1, SYNC)).collect(),
                UNIT,
                MIN_MATCH,
            ),
            rate,
            chains: Vec::new(),
            color: None,
            color_run: (0, 0),
            color_seen: 0.0,
            freq,
            now: 0,
        }
    }

    /// Bits de la ráfaga cuyo sincronismo está en `at`, desde el símbolo `from`.
    fn bits(&self, s: &Sync, at: f64, from: i32, count: usize) -> Vec<bool> {
        self.signal.bits(s, at, from - HALF as i32, count)
    }

    fn on_sync(&mut self, s: Sync, out: &mut Vec<Event>) {
        let period = PERIOD * self.signal.sps;
        let same = |c: &Chain| {
            let turns = (s.at - c.sync.at) / period;
            source(&c.sync) == source(&s) && (turns - turns.round()).abs() * PERIOD < 3.0
        };
        let i = match self.chains.iter().position(same) {
            Some(i) => i,
            None => {
                self.chains.push(Chain {
                    sync: s,
                    next: 0,
                    slots: [0; 2],
                    embedded: Vec::new(),
                    good: (0, 0),
                    bad: 0,
                    alias: [None; 4],
                    call: None,
                    seen: s.at,
                });
                self.chains.len() - 1
            }
        };
        let c = &mut self.chains[i];
        c.sync = s;
        c.next = 0;
        c.embedded.clear();
        // Los de datos son los de voz al revés.
        if !s.inverted {
            c.next = 1;
            c.bad = 0;
            self.read_slot(i, s.at, out);
            self.emit_voice(i, s.at, out);
            return;
        }
        let bits = self.bits(&s, s.at, 0, 132);
        let slot_type: Vec<bool> = [&bits[98..108], &bits[156..166]].concat();
        let (value, errors) = nearest(to_u32(&slot_type), 8, golay_20_8);
        if errors > 3 {
            return;
        }
        self.read_slot(i, s.at, out);
        self.on_color((value >> 4) as u8, s.at, out);
        let c = &mut self.chains[i];
        c.seen = s.at;
        let info = [&bits[..98], &bits[166..]].concat();
        match value & 15 {
            // Aviso de que la voz va cifrada.
            0 => {
                if let Some(call) = c.call.as_mut().filter(|c| !c.encrypted) {
                    call.encrypted = true;
                    out.push(Event::Call(call.clone()));
                }
            }
            kind @ (1 | 2) => {
                let Some(mut lc) = bptc_decode(&info) else {
                    return;
                };
                let mask = if kind == 1 { 0x96 } else { 0x99 };
                lc[9..].iter_mut().for_each(|b| *b ^= mask);
                if !rs_12_9_ok(&lc) {
                    return;
                }
                if kind == 1 {
                    self.on_link_control(i, &lc, out);
                } else {
                    c.good.0 = 0;
                    end_call(&mut c.call, self.now, out);
                }
            }
            6 => {
                let Some(d) = bptc_decode(&info) else { return };
                if crc_ccitt(&d[..10]) ^ 0xCCCC == u16::from_be_bytes([d[10], d[11]]) {
                    let ids = Ids {
                        from: be24(&d[5..8]),
                        to: be24(&d[2..5]),
                        group: d[0] & 0x80 != 0,
                    };
                    self.on_ids(i, "data", ids, 0, out);
                }
            }
            // Reposo: el repetidor está en el aire pero no habla nadie.
            9 => {
                c.good.0 = 0;
                end_call(&mut c.call, self.now, out);
            }
            _ => {}
        }
    }

    /// Ráfaga de voz sin sincronismo: lleva en su lugar el color y un pedazo de señalización.
    fn on_voice(&mut self, i: usize, at: f64, out: &mut Vec<Event>) {
        let bits = self.bits(&self.chains[i].sync, at, HALF as i32, SYNC);
        let c = &mut self.chains[i];
        let k = c.next;
        c.next = if k < 17 { k + 1 } else { 0 };
        if k.is_multiple_of(6) {
            c.embedded.clear();
            c.bad += 1;
            self.emit_voice(i, at, out);
            return;
        }
        let emb: Vec<bool> = [&bits[..8], &bits[40..]].concat();
        let (value, errors) = nearest(to_u32(&emb), 7, qr_16_7);
        let color = (value >> 3) as u8;
        // Las llamadas que se agarran empezadas no tienen encabezado: alcanza con ver voz.
        if errors > 2 {
            c.good.0 = 0;
            c.bad += 1;
        } else if c.good.1 == color {
            c.good.0 += 1;
        } else {
            c.good = (1, color);
        }
        if errors <= 2 {
            c.bad = 0;
        }
        let good = c.good.0 >= 2;
        if k % 6 <= 4 {
            c.embedded.extend_from_slice(&bits[8..40]);
        }
        let lc = (k % 6 == 4 && c.embedded.len() == 128)
            .then(|| embedded_lc(&c.embedded))
            .flatten();
        if good {
            c.seen = at;
            self.read_slot(i, at, out);
            self.on_color(color, at, out);
            if self.chains[i].call.is_none() {
                self.start_call(i, "voice", out);
            }
        }
        if let Some(lc) = lc {
            self.chains[i].seen = at;
            self.on_link_control(i, &lc, out);
        }
        self.emit_voice(i, at, out);
    }

    /// Entrega la voz de una ráfaga. Las cifradas no se pueden decodificar, y con varias
    /// ráfagas malas seguidas lo que hay es ruido.
    fn emit_voice(&self, i: usize, at: f64, out: &mut Vec<Event>) {
        let c = &self.chains[i];
        let Some(call) = c
            .call
            .as_ref()
            .filter(|x| x.kind == "voice" && !x.encrypted)
        else {
            return;
        };
        if c.bad > 1 {
            return;
        }
        let after = (HALF as i32) + SYNC as i32;
        let bits = [
            self.bits(&c.sync, at, 0, HALF as usize),
            self.bits(&c.sync, at, after, HALF as usize),
        ]
        .concat();
        out.push(Event::Voice {
            call: call.id,
            slot: call.slot,
            rate: AMBE2_3600,
            frames: to_bytes(&bits),
        });
    }

    /// Datos de la llamada: en el encabezado, o repartidos dentro de la voz.
    fn on_link_control(&mut self, i: usize, lc: &[u8], out: &mut Vec<Event>) {
        match lc[0] & 0x3F {
            kind @ (0 | 3) => {
                let ids = Ids {
                    from: be24(&lc[6..9]),
                    to: be24(&lc[3..6]),
                    group: kind == 0,
                };
                self.on_ids(i, "voice", ids, lc[2], out);
            }
            block @ 4..=7 if lc[1] == 0 => {
                let c = &mut self.chains[i];
                c.alias[block as usize - 4] = lc[2..9].try_into().ok();
                if let (Some(alias), Some(call)) = (alias_text(&c.alias), &mut c.call)
                    && call.alias.as_ref() != Some(&alias)
                {
                    call.alias = Some(alias);
                    out.push(Event::Call(call.clone()));
                }
            }
            _ => {}
        }
    }

    fn on_ids(&mut self, i: usize, kind: &str, ids: Ids, options: u8, out: &mut Vec<Event>) {
        let now = self.now;
        let c = &mut self.chains[i];
        let from = Some(ids.from.to_string());
        // Otro habla sin que se haya oído el final del anterior.
        if c.call
            .as_ref()
            .is_some_and(|x| x.kind != kind || (x.from.is_some() && x.from != from))
        {
            c.good.0 = 0;
            end_call(&mut c.call, now, out);
        }
        if c.call.is_none() {
            self.start_call(i, kind, out);
        }
        let Some(call) = &mut self.chains[i].call else {
            return;
        };
        let new = CallInfo {
            from,
            to: Some(ids.to.to_string()),
            group: Some(ids.group),
            emergency: call.emergency || options & 0x80 != 0,
            encrypted: call.encrypted || options & 0x40 != 0,
            ..call.clone()
        };
        if new != *call {
            *call = new;
            out.push(Event::Call(call.clone()));
        }
    }

    fn start_call(&mut self, i: usize, kind: &str, out: &mut Vec<Event>) {
        let c = &mut self.chains[i];
        c.alias = [None; 4];
        let call = CallInfo {
            slot: c.slot(),
            color: Some(self.color_run.0.into()),
            ..new_call(DigitalMode::Dmr, kind, self.freq, self.now)
        };
        out.push(Event::Call(call.clone()));
        c.call = Some(call);
    }

    /// El repetidor anuncia antes de cada ráfaga de qué canal de tiempo es.
    fn read_slot(&mut self, i: usize, at: f64, out: &mut Vec<Event>) {
        let sync = self.chains[i].sync;
        if source(&sync) != Source::Base {
            return;
        }
        let bits = self.bits(&sync, at, -12, 12);
        let c = &mut self.chains[i];
        let mut tact = [0, 4, 8, 12, 14, 18, 22].map(|k| bits[k]);
        let received = tact;
        if HAMMING_7_4.correct(&mut tact) && tact == received {
            if c.slots.iter().sum::<u32>() > 20 {
                c.slots = c.slots.map(|n| n / 2);
            }
            c.slots[usize::from(tact[1])] += 1;
            // El primer aviso pudo llegar mal.
            let slot = c.slot();
            if let Some(call) = c.call.as_mut().filter(|c| c.slot != slot) {
                call.slot = slot;
                out.push(Event::Call(call.clone()));
            }
        }
    }

    fn on_color(&mut self, color: u8, at: f64, out: &mut Vec<Event>) {
        self.color_run = match self.color_run {
            (c, n) if c == color => (c, n + 1),
            _ => (color, 1),
        };
        if self.color_run.1 >= 2 {
            self.color_seen = at;
            if self.color != Some(color) {
                self.color = Some(color);
                out.push(Event::Signal {
                    on: true,
                    color: self.color.map(u16::from),
                });
            }
        }
    }

    fn expire(&mut self, at: f64, out: &mut Vec<Event>) {
        let limit = at - TIMEOUT * self.rate;
        let now = self.now;
        self.chains.retain_mut(|c| {
            let keep = c.seen > limit;
            if !keep {
                c.good.0 = 0;
                end_call(&mut c.call, now - (TIMEOUT * 1000.0) as i64, out);
            }
            keep
        });
        if self.color.is_some() && self.color_seen < limit {
            self.color = None;
            self.color_run = (0, 0);
            out.push(LOST);
        }
    }
}

impl Protocol for Dmr {
    fn push(&mut self, hz: &[f32], now: i64, out: &mut Vec<Event>) {
        self.now = now;
        self.signal.push(hz);
        self.finder.search(&self.signal);
        let sps = self.signal.sps;
        let end = self.signal.end();
        // En orden: cada ráfaga cuando ya llegó entera.
        let ready = end - (HALF + SYNC as f64 + 2.0) * sps;
        loop {
            let voice = self
                .chains
                .iter()
                .enumerate()
                .filter(|(_, c)| c.next > 0)
                .map(|(i, c)| (i, c.sync.at + c.next as f64 * PERIOD * sps))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            let sync = self.finder.found.front().map(|s| s.at);
            // Si hay un sincronismo donde se esperaba voz, vale el sincronismo.
            match (voice, sync) {
                (v, Some(at)) if at <= ready && v.is_none_or(|v| at < v.1 + 3.0 * sps) => {
                    let s = self.finder.found.pop_front().expect("recién visto");
                    self.on_sync(s, out);
                }
                (Some((i, at)), _) if at <= ready => self.on_voice(i, at, out),
                _ => break,
            }
        }
        self.expire(ready, out);
        self.signal
            .drop_before(ready.min(self.finder.scan) - 4.0 * PERIOD * sps);
    }

    fn finish(&mut self, out: &mut Vec<Event>) {
        for mut c in std::mem::take(&mut self.chains) {
            end_call(&mut c.call, self.now, out);
        }
        if self.color.take().is_some() {
            out.push(LOST);
        }
    }
}

struct Ids {
    from: u32,
    to: u32,
    group: bool,
}

fn be24(b: &[u8]) -> u32 {
    u32::from_be_bytes([0, b[0], b[1], b[2]])
}

/// Señalización repartida en cuatro ráfagas de voz: 8 filas de 16 bits que se mandan por columnas.
fn embedded_lc(bits: &[bool]) -> Option<Vec<u8>> {
    let mut rows: Vec<Vec<bool>> = (0..8)
        .map(|r| (0..16).map(|c| bits[c * 8 + r]).collect())
        .collect();
    for row in &mut rows[..7] {
        if !HAMMING_16_11.correct(row) {
            return None;
        }
    }
    if (0..16).any(|c| rows.iter().fold(false, |a, r| a ^ r[c])) {
        return None;
    }
    let data: Vec<bool> = rows[..7]
        .iter()
        .enumerate()
        .flat_map(|(r, row)| &row[..if r < 2 { 11 } else { 10 }])
        .copied()
        .collect();
    let check = to_u32(&rows[2..7].iter().map(|r| r[10]).collect::<Vec<_>>());
    let lc = to_bytes(&data);
    let sum: u32 = lc.iter().map(|&b| b as u32).sum();
    (sum % 31 == check).then_some(lc)
}

/// Nombre que manda la radio, en hasta cuatro bloques; `None` si todavía falta alguno.
fn alias_text(blocks: &[Option<[u8; 7]>; 4]) -> Option<String> {
    let head = blocks[0]?;
    let (format, len) = (head[0] >> 6, (head[0] >> 1 & 31) as usize);
    let bits_needed = match format {
        0 => 7 + 7 * len,
        3 => 8 + 16 * len,
        _ => 8 + 8 * len,
    };
    let count = bits_needed.div_ceil(56).min(4);
    let bytes: Vec<u8> = blocks[..count]
        .iter()
        .copied()
        .collect::<Option<Vec<_>>>()?
        .concat();
    let text: String = match format {
        0 => {
            let bit = |i: usize| bytes.get(i / 8).map_or(0, |b| b >> (7 - i % 8) & 1);
            (0..len)
                .map(|k| (0..7).fold(0u8, |a, j| a << 1 | bit(7 + k * 7 + j)) as char)
                .collect()
        }
        1 => bytes[1..].iter().take(len).map(|&b| b as char).collect(),
        2 => String::from_utf8_lossy(&bytes[1..bytes.len().min(1 + len)]).into(),
        _ => {
            let units: Vec<u16> = bytes[1..]
                .as_chunks::<2>()
                .0
                .iter()
                .take(len)
                .map(|b| u16::from_be_bytes([b[0], b[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        }
    };
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::fec::testing::*;
    use super::super::fsk::testing::*;
    use super::super::voice::testing::{calls, voice as voice_of};
    use super::*;

    fn modulated(syms: &[f32], center: f32, noise_hz: f32) -> Vec<f32> {
        modulate(syms, UNIT, center, noise_hz)
    }

    fn sync_word(source: Source, voice: bool) -> Vec<bool> {
        let w = SYNCS.iter().find(|s| s.0 == source).unwrap().1;
        let w = if voice { w } else { w ^ 0xAAAA_AAAA_AAAA };
        (0..48).rev().map(|i| w >> i & 1 == 1).collect()
    }

    /// Ráfaga con su aviso de canal de tiempo delante.
    fn with_cach(slot: u8, burst: Vec<bool>) -> Vec<bool> {
        let mut tact = vec![true, slot == 2, false, false, false, false, false];
        encode(&HAMMING_7_4, &mut tact);
        let mut cach = vec![false; 24];
        for (k, b) in [0, 4, 8, 12, 14, 18, 22].into_iter().zip(tact) {
            cach[k] = b;
        }
        [cach, burst].concat()
    }

    fn data_burst(source: Source, color: u8, kind: u8, payload: &[u8]) -> Vec<bool> {
        let info = bptc_encode(payload);
        let st = to_bits(golay_20_8((color << 4 | kind) as u32), 20);
        [
            &info[..98],
            &st[..10],
            &sync_word(source, false),
            &st[10..],
            &info[98..],
        ]
        .concat()
    }

    fn lc_burst(source: Source, color: u8, kind: u8, lc: &[u8]) -> Vec<bool> {
        let mask = if kind == 1 { 0x96 } else { 0x99 };
        let p = rs_12_9(lc).map(|b| b ^ mask);
        data_burst(source, color, kind, &[lc, &p].concat())
    }

    fn filler() -> Vec<bool> {
        noise(108, 1.0).iter().map(|x| *x > 0.0).collect()
    }

    /// Las seis ráfagas de voz (con contenido cualquiera), con `lc` repartido adentro.
    fn voice(source: Source, color: u8, lc: &[u8]) -> Vec<Vec<bool>> {
        let bits: Vec<bool> = lc.iter().flat_map(|&b| to_bits(b as u32, 8)).collect();
        let check = to_bits(lc.iter().map(|&b| b as u32).sum::<u32>() % 31, 5);
        let mut rows = vec![vec![false; 16]; 8];
        let mut at = 0;
        for r in 0..7 {
            let n = if r < 2 { 11 } else { 10 };
            rows[r][..n].copy_from_slice(&bits[at..at + n]);
            at += n;
            if r >= 2 {
                rows[r][10] = check[r - 2];
            }
            encode(&HAMMING_16_11, &mut rows[r]);
        }
        for c in 0..16 {
            rows[7][c] = (0..7).fold(false, |a, r| a ^ rows[r][c]);
        }
        let sent: Vec<bool> = (0..128).map(|i| rows[i % 8][i / 8]).collect();
        let filler = filler();
        (0..6)
            .map(|k| {
                let middle = if k == 0 {
                    sync_word(source, true)
                } else {
                    let emb = to_bits(qr_16_7((color << 3) as u32), 16);
                    let part = if k <= 4 {
                        sent[(k - 1) * 32..k * 32].to_vec()
                    } else {
                        vec![false; 32]
                    };
                    [&emb[..8], &part, &emb[8..]].concat()
                };
                [&filler[..], &middle, &filler].concat()
            })
            .collect()
    }

    fn receive(hz: &[f32]) -> Vec<Event> {
        super::super::voice::testing::receive(&mut Dmr::new(RATE, 439_000_000), hz)
    }

    fn group_lc(from: u32, to: u32) -> Vec<u8> {
        [
            &[0, 0, 0][..],
            &to.to_be_bytes()[1..],
            &from.to_be_bytes()[1..],
        ]
        .concat()
    }

    /// Alias "LU1ABC Pablo" en 8 bits: encabezado y un bloque.
    fn alias_lcs() -> [Vec<u8>; 2] {
        let name = b"LU1ABC Prueb";
        let head = 1 << 6 | (name.len() as u8) << 1;
        let mut second = [&[5, 0][..], &name[6..]].concat();
        second.resize(9, 0);
        [[&[4, 0, head][..], &name[..6]].concat(), second]
    }

    /// Un repetidor con una llamada en el canal 2 y nada en el 1.
    fn repeater() -> Vec<f32> {
        let lc = group_lc(7_220_001, 91);
        let idle = data_burst(Source::Base, 1, 9, &[0; 12]);
        let mut two = vec![lc_burst(Source::Base, 1, 1, &lc); 2];
        let [a, b] = alias_lcs();
        for l in [&lc, &a, &b, &lc] {
            two.extend(voice(Source::Base, 1, l));
        }
        two.extend(vec![lc_burst(Source::Base, 1, 2, &lc); 2]);
        two.extend(vec![idle.clone(); 3]);
        two.into_iter()
            .enumerate()
            .flat_map(|(k, burst)| {
                // El primer aviso de canal llega mal.
                let slot = if k == 0 { 1 } else { 2 };
                to_symbols(&[with_cach(1, idle.clone()), with_cach(slot, burst)].concat())
            })
            .collect()
    }

    #[test]
    fn follows_a_call_through_a_repeater() {
        for (center, noise_hz) in [(0.0, 0.0), (900.0, 700.0), (-900.0, 700.0)] {
            let events = receive(&modulated(&repeater(), center, noise_hz));
            assert!(events.contains(&Event::Signal {
                on: true,
                color: Some(1)
            }));
            let list = calls(&events);
            assert_eq!(list.len(), 1, "{center}: {list:?}");
            let c = &list[0];
            assert_eq!(c.from.as_deref(), Some("7220001"));
            assert_eq!(c.to.as_deref(), Some("91"));
            assert_eq!((c.slot, c.color, c.group), (Some(2), Some(1), Some(true)));
            assert_eq!(c.alias.as_deref(), Some("LU1ABC Prueb"));
            // 26 ráfagas de 60 ms.
            let took = c.end.unwrap() - c.start;
            assert!((1300..1700).contains(&took), "{took}");
            // Las 24 ráfagas de voz, tal como se mandaron.
            let half = filler();
            let sent = to_bytes(&[&half[..], &half].concat());
            let voice = voice_of(&events);
            assert_eq!(voice.len(), 24 * 27);
            let errors: u32 = voice
                .iter()
                .zip(sent.iter().cycle())
                .map(|(a, b)| (a ^ b).count_ones())
                .sum();
            assert!(errors < 24 * 216 / 100, "{errors}");
        }
    }

    #[test]
    fn joins_a_call_already_started() {
        let s = repeater();
        let events = receive(&modulated(&s[288 * 5 + 77..], 0.0, 300.0));
        let list = calls(&events);
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].from.as_deref(), Some("7220001"));
        assert_eq!(list[0].slot, Some(2));
    }

    #[test]
    fn hears_a_radio_in_simplex() {
        let mut lc = group_lc(1234, 5678);
        lc[0] = 3;
        lc[2] = 0xC0;
        let mut bursts = vec![lc_burst(Source::Mobile, 7, 1, &lc)];
        bursts.extend(voice(Source::Mobile, 7, &lc));
        let syms: Vec<f32> = bursts
            .iter()
            .flat_map(|b| [to_symbols(b), vec![0.0; 156]].concat())
            .collect();
        let mut hz = modulated(&syms, 0.0, 200.0);
        // Se corta sin terminador: la llamada se cierra sola.
        hz.extend(noise(3 * RATE as usize, 2500.0));
        let events = receive(&hz);
        let list = calls(&events);
        assert_eq!(list.len(), 1, "{list:?}");
        let c = &list[0];
        assert_eq!((c.slot, c.color, c.group), (None, Some(7), Some(false)));
        assert!(c.encrypted && c.emergency && c.end.is_some());
        // La voz cifrada no se entrega.
        assert!(!events.iter().any(|e| matches!(e, Event::Voice { .. })));
        assert_eq!(events.last(), Some(&LOST));
    }

    #[test]
    fn noise_gives_nothing() {
        assert_eq!(receive(&noise(20 * RATE as usize, 2500.0)), vec![]);
    }

    #[test]
    fn alias_in_every_format() {
        let seven: Vec<bool> = "Ana".bytes().flat_map(|c| to_bits(c as u32, 7)).collect();
        let mut bits = [to_bits(3, 7), seven].concat();
        bits.resize(56, false);
        let one = |b: Vec<u8>| alias_text(&[b.try_into().ok(), None, None, None]);
        assert_eq!(one(to_bytes(&bits)).as_deref(), Some("Ana"));
        let utf8 = [&[2 << 6 | 3 << 1][..], "ñu".as_bytes(), &[0; 3]].concat();
        assert_eq!(one(utf8).as_deref(), Some("ñu"));
        let utf16 = vec![3 << 6 | 2 << 1, 0, 0xF1, 0, 0x75, 0, 0];
        assert_eq!(one(utf16).as_deref(), Some("ñu"));
        // Falta el segundo bloque.
        assert_eq!(one(alias_lcs()[0][2..].to_vec()), None);
    }

    /// Errores del código de Golay (24,12) de una trama de voz.
    fn golay_errors(frame: &[u8]) -> u32 {
        // Dónde está cada bit en la trama, del 23 al 0.
        const PLACE: [usize; 24] = [
            0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48, 52, 56, 60, 64, 68, 1, 5, 9, 13, 17,
            21,
        ];
        let word = PLACE.iter().fold(0u32, |w, &p| {
            w << 1 | u32::from(frame[p / 8] >> (7 - p % 8) & 1)
        });
        nearest(word, 12, golay_24_12).1
    }

    /// `DMR_FILE`: una grabación (ver `recording`); `DMR_SCALE`: a cuántos Hz equivale cada unidad.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let path = std::env::var("DMR_FILE").unwrap();
        let scale = std::env::var("DMR_SCALE").map_or(1.0, |s| s.parse().unwrap());
        let events = receive(&recording(&path, scale));
        for e in events.iter().filter(|e| !matches!(e, Event::Voice { .. })) {
            println!("{e:?}");
        }
        // Los 24 primeros bits de cada trama (los más importantes) son un código de Golay: si
        // el orden de los bits está bien, casi no hay errores. Al azar darían unos 3,4.
        let voice = voice_of(&events);
        let errors: u32 = voice.chunks(9).map(golay_errors).sum();
        let frames = voice.len() / 9;
        println!(
            "{frames} tramas de voz, {:.2} errores por trama",
            errors as f32 / frames as f32
        );
    }
}
