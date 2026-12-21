//! DMR (ETSI TS 102 361): 4FSK a 4800 símbolos por segundo, dos canales de tiempo de 30 ms.
//!
//! Trabaja sobre el IQ del receptor, no sobre el audio: baja el canal a banda base, lo demodula
//! en FM y busca los sincronismos por correlación. De cada ráfaga saca el código de color, el
//! canal de tiempo y los datos de la llamada (quién habla, a quién y su alias). La voz va
//! comprimida con AMBE+2: la decodifica codecserver, si está configurado.

use super::codec::{AMBE2_3600, Codec};
use super::fec::*;
use super::{Context, DigitalMode};
use crate::dsp::DspOutput;
use crate::receiver::IqBlock;
use rsdr_core::protocol::CallInfo;
use rsdr_dsp::Complex32;
use rsdr_dsp::fir::{ComplexFir, Decimator, complex_bandpass, smooth_decimation};
use rsdr_dsp::nco::Shifter;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

const BAUD: f64 = 4800.0;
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

fn sync_symbols(word: u64) -> [f32; SYNC] {
    std::array::from_fn(|i| {
        if word >> (2 * (SYNC - 1 - i)) & 3 == 1 {
            1.0
        } else {
            -1.0
        }
    })
}

/// Filtro de raíz de coseno realzado (α = 0,2), igual al del transmisor.
fn rrc(sps: f64) -> Vec<f32> {
    use std::f64::consts::PI;
    const A: f64 = 0.2;
    let half = (4.0 * sps).round() as i64;
    let h: Vec<f64> = (-half..=half)
        .map(|n| {
            let t = n as f64 / sps;
            let d = 1.0 - (4.0 * A * t).powi(2);
            if n == 0 {
                1.0 - A + 4.0 * A / PI
            } else if d.abs() < 1e-6 {
                let x = PI / (4.0 * A);
                A / 2f64.sqrt() * ((1.0 + 2.0 / PI) * x.sin() + (1.0 - 2.0 / PI) * x.cos())
            } else {
                ((PI * t * (1.0 - A)).sin() + 4.0 * A * t * (PI * t * (1.0 + A)).cos())
                    / (PI * t * d)
            }
        })
        .collect();
    let sum: f64 = h.iter().sum();
    h.iter().map(|x| (x / sum) as f32).collect()
}

/// Un sincronismo encontrado: dónde empieza y cómo se leen los símbolos a su alrededor.
#[derive(Clone, Copy, Debug)]
struct Sync {
    at: f64,
    source: Source,
    voice: bool,
    /// Corrimiento y escala de la señal (Hz).
    center: f32,
    unit: f32,
    quality: f32,
}

/// Señal filtrada, con posiciones absolutas (en muestras).
struct Signal {
    sps: f64,
    taps: Vec<f32>,
    raw: Vec<f32>,
    y: Vec<f32>,
    /// Posición de `y[0]`.
    base: u64,
}

impl Signal {
    fn new(rate: f64) -> Self {
        let sps = rate / BAUD;
        let taps = rrc(sps);
        Self {
            sps,
            raw: vec![0.0; taps.len() - 1],
            taps,
            y: Vec::new(),
            base: 0,
        }
    }

    fn push(&mut self, hz: &[f32]) {
        self.raw.extend_from_slice(hz);
        let n = self.taps.len();
        self.y.extend(
            self.raw
                .windows(n)
                .map(|w| w.iter().zip(&self.taps).map(|(a, b)| a * b).sum::<f32>()),
        );
        self.raw.drain(..self.raw.len() + 1 - n);
    }

    fn end(&self) -> f64 {
        self.base as f64 + self.y.len() as f64
    }

    fn drop_before(&mut self, at: f64) {
        let n = (at.max(0.0) as u64).saturating_sub(self.base) as usize;
        // De a mucho, para no correr la memoria en cada bloque.
        if n > 20_000 {
            self.y.drain(..n);
            self.base += n as u64;
        }
    }

    fn value(&self, at: f64) -> f32 {
        let p = (at - self.base as f64).max(0.0);
        let (i, f) = (p as usize, p.fract() as f32);
        match (self.y.get(i), self.y.get(i + 1)) {
            (Some(a), Some(b)) => a + (b - a) * f,
            _ => 0.0,
        }
    }

    /// El sincronismo que más se parece a lo que empieza en `at`.
    fn compare(&self, at: f64, patterns: &[(Source, [f32; SYNC])]) -> Sync {
        let v: [f32; SYNC] = std::array::from_fn(|k| self.value(at + k as f64 * self.sps));
        let n = SYNC as f32;
        let mean = v.iter().sum::<f32>() / n;
        let power: f32 = v.iter().map(|x| (x - mean) * (x - mean)).sum();
        let mut best = Sync {
            at,
            source: Source::Base,
            voice: true,
            center: 0.0,
            unit: 0.0,
            quality: 0.0,
        };
        for (source, p) in patterns {
            let pm = p.iter().sum::<f32>() / n;
            let pp = n - pm * pm * n;
            let cov: f32 = v.iter().zip(p).map(|(x, p)| (x - mean) * (p - pm)).sum();
            let quality = cov.abs() / (power * pp).sqrt().max(1e-9);
            if quality > best.quality {
                let slope = cov / pp;
                best = Sync {
                    at,
                    source: *source,
                    voice: cov > 0.0,
                    center: mean - slope * pm,
                    unit: slope.abs() / 3.0,
                    quality,
                };
            }
        }
        best
    }

    /// `count` símbolos (dos bits cada uno) desde el símbolo `from` de la ráfaga.
    fn bits(&self, s: &Sync, at: f64, from: i32, count: usize) -> Vec<bool> {
        (0..count)
            .flat_map(|k| {
                let t = at + (from as f64 + k as f64 - HALF) * self.sps;
                let v = (self.value(t) - s.center) / s.unit;
                [v < 0.0, v.abs() > 2.0]
            })
            .collect()
    }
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
        match (self.sync.source, self.slots) {
            (Source::Direct(n), _) => Some(n),
            (_, [0, 0]) => None,
            (_, [a, b]) => Some(if a >= b { 1 } else { 2 }),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Empezó, cambió o terminó una llamada.
    Call(CallInfo),
    /// Código de color de la señal, o `None` si se perdió.
    Color(Option<u8>),
    /// 60 ms de voz comprimida de la llamada `call`: tres tramas de 72 bits.
    Voice {
        call: u64,
        slot: Option<u8>,
        frames: Vec<u8>,
    },
}

/// Decodificador de un canal, a partir de la frecuencia instantánea en Hz.
pub struct Dmr {
    signal: Signal,
    patterns: Vec<(Source, [f32; SYNC])>,
    rate: f64,
    scan: f64,
    candidate: Option<Sync>,
    found: std::collections::VecDeque<Sync>,
    chains: Vec<Chain>,
    color: Option<u8>,
    /// Color de la última ráfaga y cuántas veces seguidas apareció.
    color_run: (u8, u32),
    color_seen: f64,
    freq: u64,
    now: i64,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl Dmr {
    pub fn new(rate: f64, freq: u64) -> Self {
        Self {
            signal: Signal::new(rate),
            patterns: SYNCS.iter().map(|&(s, w)| (s, sync_symbols(w))).collect(),
            rate,
            scan: 0.0,
            candidate: None,
            found: Default::default(),
            chains: Vec::new(),
            color: None,
            color_run: (0, 0),
            color_seen: 0.0,
            freq,
            now: 0,
        }
    }

    pub fn push(&mut self, hz: &[f32], now: i64, out: &mut Vec<Event>) {
        self.now = now;
        self.signal.push(hz);
        self.search();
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
            let sync = self.found.front().map(|s| s.at);
            // Si hay un sincronismo donde se esperaba voz, vale el sincronismo.
            match (voice, sync) {
                (v, Some(at)) if at <= ready && v.is_none_or(|v| at < v.1 + 3.0 * sps) => {
                    let s = self.found.pop_front().expect("recién visto");
                    self.on_sync(s, out);
                }
                (Some((i, at)), _) if at <= ready => self.on_voice(i, at, out),
                _ => break,
            }
        }
        self.expire(ready, out);
        self.signal
            .drop_before(ready.min(self.scan) - 4.0 * PERIOD * sps);
    }

    /// Termina lo que estaba en curso.
    pub fn finish(&mut self, out: &mut Vec<Event>) {
        for mut c in std::mem::take(&mut self.chains) {
            end_call(&mut c, self.now, out);
        }
        if self.color.take().is_some() {
            out.push(Event::Color(None));
        }
    }

    /// Busca sincronismos en lo que llegó, y se queda con el máximo de cada uno.
    fn search(&mut self) {
        let sps = self.signal.sps;
        let last = self.signal.end() - (SYNC as f64 + 1.0) * sps;
        while self.scan < last {
            let s = self.signal.compare(self.scan, &self.patterns);
            if s.quality > MIN_MATCH && self.candidate.is_none_or(|c| s.quality > c.quality) {
                self.candidate = Some(s);
            }
            if let Some(c) = self.candidate
                && self.scan - c.at > 1.5 * sps
            {
                self.candidate = None;
                let c = [-1.2, -0.8, -0.4, 0.4, 0.8, 1.2]
                    .iter()
                    .map(|d| self.signal.compare(c.at + d, &self.patterns))
                    .fold(c, |a, b| if b.quality > a.quality { b } else { a });
                if (UNIT * 0.6..UNIT * 1.5).contains(&c.unit) && c.center.abs() < 2_500.0 {
                    self.found.push_back(c);
                }
            }
            // Hay unas diez muestras por símbolo: alcanza con mirar una de cada dos.
            self.scan += 2.0;
        }
    }

    fn on_sync(&mut self, s: Sync, out: &mut Vec<Event>) {
        let period = PERIOD * self.signal.sps;
        let same = |c: &Chain| {
            let turns = (s.at - c.sync.at) / period;
            c.sync.source == s.source && (turns - turns.round()).abs() * PERIOD < 3.0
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
        if s.voice {
            c.next = 1;
            c.bad = 0;
            self.read_slot(i, s.at, out);
            self.emit_voice(i, s.at, out);
            return;
        }
        let bits = self.signal.bits(&s, s.at, 0, 132);
        let slot_type: Vec<bool> = [&bits[98..108], &bits[156..166]].concat();
        let (value, errors) = nearest(to_u32(&slot_type), 255, golay_20_8);
        if errors > 3 {
            return;
        }
        self.read_slot(i, s.at, out);
        self.on_color(value >> 4, s.at, out);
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
                    end_call(c, self.now, out);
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
            9 => end_call(c, self.now, out),
            _ => {}
        }
    }

    /// Ráfaga de voz sin sincronismo: lleva en su lugar el color y un pedazo de señalización.
    fn on_voice(&mut self, i: usize, at: f64, out: &mut Vec<Event>) {
        let c = &mut self.chains[i];
        let k = c.next;
        c.next = if k < 17 { k + 1 } else { 0 };
        if k.is_multiple_of(6) {
            c.embedded.clear();
            c.bad += 1;
            self.emit_voice(i, at, out);
            return;
        }
        let bits = self.signal.bits(&c.sync, at, HALF as i32, SYNC);
        let emb: Vec<bool> = [&bits[..8], &bits[40..]].concat();
        let (value, errors) = nearest(to_u32(&emb), 127, qr_16_7);
        let color = value >> 3;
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
            self.signal.bits(&c.sync, at, 0, HALF as usize),
            self.signal.bits(&c.sync, at, after, HALF as usize),
        ]
        .concat();
        out.push(Event::Voice {
            call: call.id,
            slot: call.slot,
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
            end_call(c, now, out);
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
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            mode: DigitalMode::Dmr.name().into(),
            kind: kind.into(),
            freq: self.freq,
            slot: c.slot(),
            color: Some(self.color_run.0),
            start: self.now,
            end: None,
            ..Default::default()
        };
        out.push(Event::Call(call.clone()));
        c.call = Some(call);
    }

    /// El repetidor anuncia antes de cada ráfaga de qué canal de tiempo es.
    fn read_slot(&mut self, i: usize, at: f64, out: &mut Vec<Event>) {
        let c = &mut self.chains[i];
        if c.sync.source != Source::Base {
            return;
        }
        let bits = self.signal.bits(&c.sync, at, -12, 12);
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
                out.push(Event::Color(self.color));
            }
        }
    }

    fn expire(&mut self, at: f64, out: &mut Vec<Event>) {
        let limit = at - TIMEOUT * self.rate;
        let now = self.now;
        self.chains.retain_mut(|c| {
            let keep = c.seen > limit;
            if !keep {
                end_call(c, now - (TIMEOUT * 1000.0) as i64, out);
            }
            keep
        });
        if self.color.is_some() && self.color_seen < limit {
            self.color = None;
            self.color_run = (0, 0);
            out.push(Event::Color(None));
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

fn end_call(c: &mut Chain, now: i64, out: &mut Vec<Event>) {
    c.good.0 = 0;
    if let Some(mut call) = c.call.take() {
        call.end = Some(now.max(call.start));
        out.push(Event::Call(call));
    }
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
                .chunks_exact(2)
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

/// IQ del canal ya centrado → frecuencia instantánea (Hz).
struct Discriminator {
    filter: ComplexFir,
    prev: Complex32,
    scale: f32,
}

impl Discriminator {
    fn new(rate: f64) -> Self {
        Self {
            filter: ComplexFir::new(complex_bandpass(rate as f32, -6_000.0, 6_000.0, 2_500.0)),
            prev: Complex32::new(1.0, 0.0),
            scale: (rate / std::f64::consts::TAU) as f32,
        }
    }

    fn process(&mut self, iq: &mut [Complex32], out: &mut Vec<f32>) {
        self.filter.process_in_place(iq);
        out.clear();
        for &x in iq.iter() {
            out.push((x * self.prev.conj()).arg() * self.scale);
            self.prev = x;
        }
    }
}

/// Lo que el hilo necesita saber del oyente.
#[derive(Clone, Copy, PartialEq)]
struct Wanted {
    /// Frecuencia sintonizada, respecto del centro del receptor.
    offset: f64,
    /// Quiere oír la voz, y de qué canal de tiempo (`None` = el que hable).
    voice: bool,
    slot: Option<u8>,
}

/// `None` para terminar.
type Shared = Mutex<Option<Wanted>>;

/// Decodifica en un hilo propio mientras exista.
pub struct DmrDecoder {
    shared: Arc<Shared>,
    has_voice: bool,
}

impl DmrDecoder {
    pub fn spawn(ctx: &Context) -> Self {
        let shared = Arc::new(Mutex::new(Some(Wanted {
            offset: 0.0,
            voice: false,
            slot: None,
        })));
        let iq = ctx.rx.subscribe_iq();
        let state = ctx.rx.state();
        let voice = VoiceOut::new(ctx.codecserver.clone(), ctx.tx.clone());
        let (s, out) = (shared.clone(), ctx.tx.clone());
        let _ = std::thread::Builder::new()
            .name(format!("dmr-{}", ctx.rx.id))
            .spawn(move || run(&s, iq, state, voice, out));
        Self {
            shared,
            has_voice: ctx.codecserver.is_some(),
        }
    }

    fn change(&self, f: impl FnOnce(&mut Wanted)) {
        if let Some(w) = self.shared.lock().unwrap().as_mut() {
            f(w);
        }
    }
}

impl super::Decoder for DmrDecoder {
    fn needs_audio(&self) -> bool {
        false
    }

    fn tuned(&mut self, offset_hz: f64) {
        self.change(|w| w.offset = offset_hz);
    }

    fn voice(&mut self, on: bool, slot: Option<u8>) {
        self.change(|w| (w.voice, w.slot) = (on, slot));
    }

    fn has_voice(&self) -> bool {
        self.has_voice
    }
}

impl Drop for DmrDecoder {
    fn drop(&mut self) {
        *self.shared.lock().unwrap() = None;
    }
}

/// Elige qué llamada se oye y manda su voz a codecserver. Solo se conecta si alguien escucha,
/// porque un chip AMBE atiende a pocos a la vez.
struct VoiceOut {
    address: Option<String>,
    tx: mpsc::Sender<DspOutput>,
    codec: Option<Codec>,
    slot: Option<u8>,
    /// Llamada que se está oyendo, y cuándo llegó lo último.
    playing: Option<(u64, Instant)>,
}

impl VoiceOut {
    /// Sin voz durante este tiempo, se puede pasar a la otra llamada.
    const HOLD: Duration = Duration::from_millis(500);

    fn new(address: Option<String>, tx: mpsc::Sender<DspOutput>) -> Self {
        Self {
            address,
            tx,
            codec: None,
            slot: None,
            playing: None,
        }
    }

    fn set(&mut self, on: bool, slot: Option<u8>) {
        if slot != self.slot {
            self.slot = slot;
            self.playing = None;
        }
        match (on, &self.address) {
            (true, Some(address)) if self.codec.is_none() => {
                self.codec = Some(Codec::spawn(address.clone(), AMBE2_3600, self.tx.clone()));
            }
            (false, _) => self.codec = None,
            _ => {}
        }
    }

    /// Si esta es la llamada que se oye.
    fn choose(&mut self, call: u64, slot: Option<u8>, now: Instant) -> bool {
        // En directo no hay canales de tiempo para elegir.
        if self.slot.is_some() && slot.is_some() && self.slot != slot {
            return false;
        }
        if self
            .playing
            .is_some_and(|(id, last)| id != call && now - last < Self::HOLD)
        {
            return false;
        }
        self.playing = Some((call, now));
        true
    }

    fn push(&mut self, call: u64, slot: Option<u8>, frames: &[u8]) {
        if self.codec.is_some()
            && self.choose(call, slot, Instant::now())
            && let Some(codec) = &self.codec
        {
            for f in frames.chunks(9) {
                codec.decode(f);
            }
        }
    }
}

struct Channel {
    /// Con qué se armó: centro, muestras por segundo y desplazamiento.
    setup: (u64, u64, f64),
    shifter: Shifter,
    decim: Decimator,
    disc: Discriminator,
    dmr: Dmr,
}

impl Channel {
    fn new(setup: (u64, u64, f64)) -> Self {
        let (center, rate, offset) = setup;
        let rate = rate as f64;
        let total = smooth_decimation((rate / 48_000.0).floor() as usize);
        let low = rate / total as f64;
        Self {
            setup,
            shifter: Shifter::new(rate, -offset),
            decim: Decimator::new(rate, total, 9_000.0),
            disc: Discriminator::new(low),
            dmr: Dmr::new(low, (center as f64 + offset).max(0.0) as u64),
        }
    }
}

fn run(
    shared: &Shared,
    mut iq: tokio::sync::broadcast::Receiver<Arc<IqBlock>>,
    state: tokio::sync::watch::Receiver<crate::receiver::RxState>,
    mut voice: VoiceOut,
    out: mpsc::Sender<DspOutput>,
) {
    let mut channel: Option<Channel> = None;
    let (mut work, mut low, mut hz) = (Vec::new(), Vec::new(), Vec::new());
    let mut events = Vec::new();
    loop {
        let block = match iq.blocking_recv() {
            Ok(b) => Some(b),
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => None,
        };
        let wanted = *shared.lock().unwrap();
        if let Some(w) = wanted {
            voice.set(w.voice, w.slot);
        }
        let setup = block
            .as_ref()
            .zip(wanted)
            .map(|(b, w)| (state.borrow().center_hz, b.sample_rate, w.offset));
        // Otra frecuencia: lo que estaba en curso terminó.
        if channel.as_ref().map(|c| c.setup) != setup {
            if let Some(mut c) = channel.take() {
                c.dmr.finish(&mut events);
            }
            channel = setup.map(Channel::new);
        }
        if let (Some(c), Some(block)) = (&mut channel, &block) {
            work.clear();
            work.extend_from_slice(&block.samples);
            c.shifter.process_in_place(&mut work);
            low.clear();
            c.decim.process(&work, &mut low);
            c.disc.process(&mut low, &mut hz);
            c.dmr.push(&hz, super::wsjt::now_ms(), &mut events);
        }
        for e in events.drain(..) {
            let e = match e {
                Event::Voice { call, slot, frames } => {
                    voice.push(call, slot, &frames);
                    continue;
                }
                Event::Call(c) => DspOutput::Call(Box::new(c)),
                Event::Color(color) => DspOutput::Signal {
                    mode: DigitalMode::Dmr,
                    color,
                },
            };
            if out.blocking_send(e).is_err() {
                return;
            }
        }
        if channel.is_none() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fec::testing::*;
    use super::*;

    const RATE: f64 = 48_000.0;

    fn noise(count: usize, sigma: f32) -> Vec<f32> {
        let mut next = super::super::text::testing::noise(sigma);
        (0..count).map(|_| next()).collect()
    }

    fn symbols(bits: &[bool]) -> Vec<f32> {
        bits.chunks(2)
            .map(|b| if b[1] { 3.0 } else { 1.0 } * if b[0] { -1.0 } else { 1.0 })
            .collect()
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
        let st = to_bits(golay_20_8(color << 4 | kind), 20);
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
                    let emb = to_bits(qr_16_7(color << 3), 16);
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

    /// Símbolos → frecuencia, con el filtro del transmisor.
    fn modulate(syms: &[f32], center: f32, noise_hz: f32) -> Vec<f32> {
        let sps = (RATE / BAUD) as usize;
        let taps = rrc(sps as f64);
        let mut x = vec![0.0f32; syms.len() * sps + taps.len()];
        for (i, s) in syms.iter().enumerate() {
            for (k, t) in taps.iter().enumerate() {
                x[i * sps + k] += s * UNIT * t * sps as f32;
            }
        }
        let n = noise(x.len(), noise_hz);
        x.iter().zip(n).map(|(a, b)| a + b + center).collect()
    }

    fn receive(hz: &[f32]) -> Vec<Event> {
        let mut d = Dmr::new(RATE, 439_000_000);
        let mut out = Vec::new();
        for (i, c) in hz.chunks(1000).enumerate() {
            d.push(c, i as i64 * 1000 * 1000 / RATE as i64, &mut out);
        }
        out
    }

    fn calls(events: &[Event]) -> Vec<CallInfo> {
        // El último estado de cada una.
        let mut list: Vec<CallInfo> = Vec::new();
        for e in events {
            if let Event::Call(c) = e {
                match list.iter_mut().find(|x| x.id == c.id) {
                    Some(x) => *x = c.clone(),
                    None => list.push(c.clone()),
                }
            }
        }
        list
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
                symbols(&[with_cach(1, idle.clone()), with_cach(slot, burst)].concat())
            })
            .collect()
    }

    #[test]
    fn follows_a_call_through_a_repeater() {
        for (center, noise_hz) in [(0.0, 0.0), (900.0, 700.0), (-900.0, 700.0)] {
            let events = receive(&modulate(&repeater(), center, noise_hz));
            assert!(events.contains(&Event::Color(Some(1))));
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
            let voice: Vec<_> = events
                .iter()
                .filter_map(|e| match e {
                    Event::Voice { call, frames, .. } => Some((*call, frames)),
                    _ => None,
                })
                .collect();
            assert_eq!(voice.len(), 24);
            assert!(voice.iter().all(|v| v.0 == c.id));
            let errors: u32 = voice
                .iter()
                .flat_map(|v| v.1.iter().zip(&sent).map(|(a, b)| (a ^ b).count_ones()))
                .sum();
            assert!(errors < 24 * 216 / 100, "{errors}");
        }
    }

    #[test]
    fn joins_a_call_already_started() {
        let s = repeater();
        let events = receive(&modulate(&s[288 * 5 + 77..], 0.0, 300.0));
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
            .flat_map(|b| [symbols(b), vec![0.0; 156]].concat())
            .collect();
        let mut hz = modulate(&syms, 0.0, 200.0);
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
        assert_eq!(events.last(), Some(&Event::Color(None)));
    }

    #[test]
    fn one_call_is_heard_at_a_time() {
        let (tx, _rx) = mpsc::channel(1);
        let mut v = VoiceOut::new(None, tx);
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        assert!(v.choose(1, Some(1), at(0)));
        assert!(!v.choose(2, Some(2), at(30)), "sigue la primera");
        assert!(v.choose(1, Some(1), at(60)));
        assert!(v.choose(2, Some(2), at(700)), "la primera terminó");
        v.set(false, Some(1));
        assert!(!v.choose(2, Some(2), at(760)), "se eligió el otro canal");
        assert!(v.choose(3, Some(1), at(760)));
        assert!(v.choose(4, None, at(2000)), "en directo no hay canales");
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
        (0..4096u32)
            .map(|v| {
                let mut rest = v << 11;
                for bit in (11..23).rev() {
                    if rest >> bit & 1 == 1 {
                        rest ^= 0xC75 << (bit - 11);
                    }
                }
                let code = v << 11 | rest;
                ((code << 1 | code.count_ones() & 1) ^ word).count_ones()
            })
            .min()
            .unwrap()
    }

    /// `DMR_FILE`: IQ de 16 bits a 48 kHz (.wav, con I y Q cambiados), o frecuencia a 48 kHz (.dis).
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let path = std::env::var("DMR_FILE").unwrap();
        let data = std::fs::read(&path).unwrap();
        let v: Vec<f32> = data
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32)
            .collect();
        let hz = if path.ends_with(".wav") {
            let mut iq: Vec<Complex32> = v[22..]
                .chunks_exact(2)
                .map(|c| Complex32::new(c[1], c[0]))
                .collect();
            let mut hz = Vec::new();
            Discriminator::new(RATE).process(&mut iq, &mut hz);
            hz
        } else {
            let scale = std::env::var("DMR_SCALE").map_or(1.0, |s| s.parse().unwrap());
            v.iter().map(|x| x * scale).collect()
        };
        let mut d = Dmr::new(RATE, 0);
        let mut events = Vec::new();
        let mut voice = Vec::new();
        for (i, c) in hz.chunks(1000).enumerate() {
            let now = i as i64 * 1000 * 1000 / RATE as i64;
            d.push(c, now, &mut events);
            for e in events.drain(..) {
                if let Event::Voice { frames, .. } = &e {
                    voice.extend(frames);
                    continue;
                }
                println!("{:6.2} s  {e:?}", now as f64 / 1000.0);
            }
        }
        // Los 24 primeros bits de cada trama (los más importantes) son un código de Golay: si
        // el orden de los bits está bien, casi no hay errores. Al azar darían unos 3,4.
        let errors: u32 = voice.chunks(9).map(golay_errors).sum();
        let frames = voice.len() / 9;
        println!(
            "{frames} tramas de voz, {:.2} errores por trama",
            errors as f32 / frames as f32
        );
    }
}
