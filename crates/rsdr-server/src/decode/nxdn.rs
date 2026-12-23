//! NXDN (Kenwood NEXEDGE e Icom IDAS): 4FSK a 2400 símbolos por segundo en canales de 6,25 kHz, o a
//! 4800 en los de 12,5.
//!
//! Cada trama tiene 192 símbolos: un sincronismo corto, un aviso (LICH) de lo que trae, y después
//! señalización y cuatro bloques de voz o de control. Quién habla viene repartido en cuatro tramas
//! (SACCH), o entero al empezar y al terminar (FACCH1). En las redes con canal de control (RCCH)
//! también se ve a quién se le asigna cada canal.

use super::DigitalMode;
use super::codec::AMBE2_3600;
use super::fec::{to_bytes, viterbi_soft};
use super::fsk::{Finder, Signal, Sync, symbols};
use super::voice::{Event, Protocol, end_call, new_call};
use rsdr_core::protocol::CallInfo;

const SYNC_WORD: u64 = 0xC_DF59;
/// Símbolos del sincronismo, del LICH y de la trama entera.
const SYNC: usize = 10;
const LICH: usize = 8;
const FRAME: usize = 192;
const MIN_MATCH: f32 = 0.9;
/// Cuánto puede correrse el sincronismo de donde se lo espera, en símbolos.
const NEAR: f64 = 1.0;
const MAX_MISSES: u32 = 5;
/// Una asignación que deja de repetirse durante este tiempo (ms) terminó.
const ASSIGNED: i64 = 4_000;

/// El código convolucional, igual al de YSF, con el bit más nuevo en el lugar 0.
const POLYS: [u32; 2] = [0b1_1001, 0b1_0111];

/// Un bloque protegido: largo de cada renglón del intercalado, cada cuántos bits se repiten los que
/// no se mandan, cuáles son, y los bits y el polinomio de su control.
struct Block {
    row: usize,
    period: usize,
    omitted: &'static [usize],
    crc_bits: usize,
    poly: u32,
    init: u32,
}

const SACCH: Block = Block {
    row: 12,
    period: 6,
    omitted: &[5],
    crc_bits: 6,
    poly: 0x27,
    init: 0x3F,
};
const FACCH1: Block = Block {
    row: 16,
    period: 4,
    omitted: &[1],
    crc_bits: 12,
    poly: 0x80F,
    init: 0xFFF,
};
const FACCH2: Block = Block {
    row: 12,
    period: 14,
    omitted: &[3, 11],
    crc_bits: 15,
    poly: 0x4CC5,
    init: 0x7FFF,
};
/// El del canal de control.
const CAC: Block = Block {
    row: 12,
    period: 14,
    omitted: &[3, 11],
    crc_bits: 16,
    poly: 0x1021,
    init: 0x5FE7,
};

fn crc(b: &Block, bits: &[bool]) -> u32 {
    let mask = (1 << b.crc_bits) - 1;
    bits.iter().fold(b.init, |c, &bit| {
        let top = c >> (b.crc_bits - 1) & 1 == 1;
        (c << 1 ^ if top != bit { b.poly } else { 0 }) & mask
    })
}

impl Block {
    /// Los datos, sin el control, si está bien.
    fn read(&self, soft: &[f32]) -> Option<Vec<bool>> {
        let columns = soft.len() / self.row;
        let mut sent = (0..soft.len()).map(|i| soft[(i % self.row) * columns + i / self.row]);
        let total = soft.len() * self.period / (self.period - self.omitted.len());
        let coded: Vec<f32> = (0..total)
            .map(|i| {
                if self.omitted.contains(&(i % self.period)) {
                    0.0
                } else {
                    sent.next().unwrap_or_default()
                }
            })
            .collect();
        let mut bits = viterbi_soft(&coded, 5, &POLYS);
        // Los cuatro últimos solo cierran el código.
        let check = bits.len() - 4 - self.crc_bits;
        let got = bits[check..check + self.crc_bits]
            .iter()
            .fold(0, |v, &b| v << 1 | u32::from(b));
        bits.truncate(check);
        // El del canal de control va invertido.
        let expected = crc(self, &bits) ^ if self.crc_bits == 16 { 0xFFFF } else { 0 };
        (expected == got).then_some(bits)
    }
}

/// Lo que mezcla los símbolos: los que tocan van cambiados de signo.
fn scrambler() -> impl Iterator<Item = bool> {
    let mut register = 0x0E4u16;
    std::iter::repeat_with(move || {
        let out = register & 1 == 1;
        register = register >> 1 | ((register >> 4 ^ register) & 1) << 8;
        out
    })
}

/// Qué trae la trama.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lich(u8);

impl Lich {
    /// Cada símbolo trae un bit del aviso y otro que siempre es 1.
    fn parse(soft: &[f32]) -> Option<Self> {
        let ones = soft.iter().skip(1).step_by(2).filter(|&&v| v > 0.0).count();
        let v = soft
            .iter()
            .step_by(2)
            .fold(0u8, |v, &s| v << 1 | u8::from(s > 0.0));
        let parity = matches!(v & 0xF0, 0x80 | 0xB0);
        (ones >= 7 && (v & 1 == 1) == parity).then_some(Self(v))
    }

    /// 0 = canal de control, 1 y 2 = de tráfico, 3 = de tráfico en otro sistema.
    fn channel(self) -> u8 {
        self.0 >> 6
    }

    /// 0 = SACCH suelto, 1 = FACCH2, 2 = SACCH en cuatro partes, 3 = sin uso.
    fn function(self) -> u8 {
        self.0 >> 4 & 3
    }

    /// Si cada mitad de la trama trae voz.
    fn voice(self) -> [bool; 2] {
        let o = self.0 >> 2 & 3;
        [o & 2 != 0, o & 1 != 0]
    }
}

/// Mensaje de señalización: quién llama a quién.
#[derive(Clone, Debug, PartialEq)]
struct Message {
    kind: u8,
    from: u16,
    to: u16,
    group: Option<bool>,
    emergency: bool,
    encrypted: bool,
    /// Canal asignado.
    channel: u16,
}

impl Message {
    fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < 7 {
            return None;
        }
        let kind = b[0] & 0x3F;
        let two = |i: usize| {
            b.get(i..i + 2)
                .map_or(0, |v| u16::from_be_bytes([v[0], v[1]]))
        };
        Some(Self {
            kind,
            from: two(3),
            to: two(5),
            group: match b[2] >> 5 {
                0 | 1 => Some(true),
                2 => None,
                _ => Some(false),
            },
            emergency: b[1] & 0x80 != 0,
            encrypted: kind == VCALL && b.get(7).is_some_and(|v| v >> 6 != 0),
            channel: two(7) & 0x3FF,
        })
    }

    fn fill(&self, c: &mut CallInfo) {
        let id = |v: u16| (v != 0).then(|| v.to_string());
        (c.from, c.to) = (id(self.from), id(self.to));
        c.group = self.group;
        c.emergency = self.emergency;
        c.encrypted = self.encrypted;
    }
}

const VCALL: u8 = 0x01;
const VCALL_ASSIGNED: [u8; 2] = [0x04, 0x05];
const DATA_ASSIGNED: [u8; 2] = [0x0D, 0x0E];
const RELEASE: [u8; 3] = [0x07, 0x08, 0x11];
const DATA_CALL: [u8; 2] = [0x09, 0x38];

/// Decodificador de un canal, a partir de la frecuencia instantánea en Hz.
pub struct Nxdn {
    signal: Signal,
    finder: Finder,
    mode: DigitalMode,
    track: Option<(Sync, u32)>,
    /// Las partes del mensaje en curso (18 bits cada una) y cuál fue la última.
    parts: [Vec<bool>; 4],
    ran: Option<u8>,
    on: bool,
    call: Option<CallInfo>,
    /// Llamadas asignadas en el canal de control, y cuándo se avisaron por última vez.
    assigned: Vec<(CallInfo, i64)>,
    freq: u64,
    now: i64,
}

impl Nxdn {
    /// `wide`: el de canales de 12,5 kHz.
    pub fn new(rate: f64, freq: u64, wide: bool) -> Self {
        let (baud, unit, mode) = if wide {
            (4_800.0, 800.0, DigitalMode::Nxdn96)
        } else {
            (2_400.0, 350.0, DigitalMode::Nxdn)
        };
        Self {
            signal: Signal::integrated(rate, baud),
            finder: Finder::new(vec![symbols(SYNC_WORD, SYNC)], unit, MIN_MATCH),
            mode,
            track: None,
            parts: Default::default(),
            ran: None,
            on: false,
            call: None,
            assigned: Vec::new(),
            freq,
            now: 0,
        }
    }

    fn on_frame(&mut self, s: Sync, out: &mut Vec<Event>) {
        let mut soft = Vec::with_capacity(2 * (FRAME - SYNC));
        let from = s.at + SYNC as f64 * self.signal.sps;
        for (v, flip) in self
            .signal
            .track(&s, from, FRAME - SYNC)
            .into_iter()
            .zip(scrambler())
        {
            // Cuánto se inclina cada uno de los dos bits hacia el 1.
            soft.extend([if flip { v } else { -v }, v.abs() - 2.0]);
        }
        let lich = Lich::parse(&soft[..2 * LICH]);
        let body = &soft[2 * LICH..];
        let step = FRAME as f64 * self.signal.sps;
        let expected = self
            .track
            .is_some_and(|(last, _)| (s.at - last.at - step).abs() < 2.0 * NEAR * self.signal.sps);
        let Some(lich) = lich else {
            // Un parecido casual no corre el lugar de la próxima trama.
            if expected {
                let misses = self.track.map_or(0, |t| t.1) + u32::from(s.quality == 0.0);
                self.track = Some((s, misses));
                if misses > MAX_MISSES {
                    self.lose(out);
                }
            }
            return;
        };
        let read = self.content(lich, body);
        if !expected && read.is_empty() {
            return;
        }
        self.track = Some((s, 0));
        let ran = read.iter().find_map(|r| r.ran).or(self.ran);
        if !self.on || ran != self.ran {
            (self.on, self.ran) = (true, ran);
            out.push(Event::Signal {
                on: true,
                color: ran.map(u16::from),
            });
        }
        if lich.function() == 2 && lich.voice() != [false; 2] {
            self.voice(lich, body, out);
        }
        for r in read {
            if let Some(m) = r.message {
                self.on_message(&m, out);
            }
        }
    }

    /// Los bloques de señalización que llegaron bien.
    fn content(&mut self, lich: Lich, body: &[f32]) -> Vec<Read> {
        let ran = |bits: &[bool]| Some(to_bytes(&bits[..8])[0] & 0x3F);
        let mut list = Vec::new();
        if lich.channel() == 0 {
            // Del canal de control solo se leen las tramas de la estación.
            if lich.0 & 2 != 0
                && let Some(bits) = CAC.read(&body[..300])
            {
                list.push(Read {
                    ran: ran(&bits),
                    message: Message::parse(&to_bytes(&bits[8..152])),
                });
            }
            return list;
        }
        if lich.function() == 1 {
            if let Some(bits) = FACCH2.read(&body[..348]) {
                list.push(Read {
                    ran: ran(&bits),
                    message: Message::parse(&to_bytes(&bits[8..])),
                });
            }
            return list;
        }
        if let Some(bits) = SACCH.read(&body[..60]) {
            let mut message = None;
            if lich.function() == 2 {
                // La primera parte es la 3 y la última, la 0.
                let part = 3 - usize::from(to_bytes(&bits[..8])[0] >> 6);
                if part == 0 {
                    self.parts = Default::default();
                }
                self.parts[part] = bits[8..26].to_vec();
                if part == 3 && self.parts.iter().all(|p| !p.is_empty()) {
                    message = Message::parse(&to_bytes(&self.parts.concat()));
                }
            }
            list.push(Read {
                ran: ran(&bits),
                message,
            });
        }
        if lich.function() != 3 {
            for (half, voice) in body[60..].chunks(144).zip(lich.voice()) {
                if !voice && let Some(bits) = FACCH1.read(half) {
                    list.push(Read {
                        ran: None,
                        message: Message::parse(&to_bytes(&bits)),
                    });
                }
            }
        }
        list
    }

    fn voice(&mut self, lich: Lich, body: &[f32], out: &mut Vec<Event>) {
        if self.call.is_none() {
            // Se agarró empezada: quién habla se sabrá después.
            let call = new_call(self.mode, "voice", self.freq, self.now);
            out.push(Event::Call(call.clone()));
            self.call = Some(call);
        }
        let Some(call) = &self.call else { return };
        let mut frames = Vec::new();
        for (half, _) in body[60..]
            .chunks(144)
            .zip(lich.voice())
            .filter(|(_, voice)| *voice)
        {
            let bits: Vec<bool> = half.iter().map(|&v| v > 0.0).collect();
            frames.extend(bits.chunks(72).flat_map(to_bytes));
        }
        out.push(Event::Voice {
            call: call.id,
            slot: None,
            rate: AMBE2_3600,
            frames,
        });
    }

    fn on_message(&mut self, m: &Message, out: &mut Vec<Event>) {
        if RELEASE.contains(&m.kind) {
            end_call(&mut self.call, self.now, out);
        } else if m.kind == VCALL || DATA_CALL.contains(&m.kind) {
            let kind = if m.kind == VCALL { "voice" } else { "data" };
            let mut new = CallInfo::clone(
                self.call
                    .get_or_insert_with(|| new_call(self.mode, kind, self.freq, self.now)),
            );
            m.fill(&mut new);
            // Cambió quien habla sin que se oyera el final.
            if let Some(old) = &self.call
                && old.from.is_some()
                && (&old.from, &old.to) != (&new.from, &new.to)
            {
                end_call(&mut self.call, self.now, out);
                new = CallInfo {
                    id: new_call(self.mode, kind, self.freq, self.now).id,
                    start: self.now,
                    ..new
                };
            }
            new.kind = kind.into();
            new.color = self.ran.map(u16::from);
            if self.call.as_ref() != Some(&new) {
                out.push(Event::Call(new.clone()));
            }
            self.call = Some(new);
        } else if VCALL_ASSIGNED.contains(&m.kind) || DATA_ASSIGNED.contains(&m.kind) {
            let kind = if VCALL_ASSIGNED.contains(&m.kind) {
                "voice"
            } else {
                "data"
            };
            let mut new = new_call(self.mode, kind, self.freq, self.now);
            m.fill(&mut new);
            new.color = self.ran.map(u16::from);
            new.channel = Some(m.channel);
            let same =
                |c: &CallInfo| (&c.from, &c.to, c.channel) == (&new.from, &new.to, new.channel);
            match self.assigned.iter_mut().find(|(c, _)| same(c)) {
                Some((_, seen)) => *seen = self.now,
                None => {
                    out.push(Event::Call(new.clone()));
                    self.assigned.push((new, self.now));
                }
            }
        }
    }

    fn close_assigned(&mut self, before: i64, out: &mut Vec<Event>) {
        self.assigned.retain_mut(|(c, seen)| {
            let keep = *seen >= before;
            if !keep {
                c.end = Some(*seen);
                out.push(Event::Call(c.clone()));
            }
            keep
        });
    }

    fn lose(&mut self, out: &mut Vec<Event>) {
        end_call(&mut self.call, self.now, out);
        self.track = None;
        self.parts = Default::default();
        self.ran = None;
        if std::mem::take(&mut self.on) {
            out.push(Event::Signal {
                on: false,
                color: None,
            });
        }
    }
}

struct Read {
    /// Número que distingue a las redes que comparten la frecuencia.
    ran: Option<u8>,
    message: Option<Message>,
}

impl Protocol for Nxdn {
    fn push(&mut self, hz: &[f32], now: i64, out: &mut Vec<Event>) {
        self.now = now;
        self.signal.push(hz);
        self.finder.search(&self.signal);
        let sps = self.signal.sps;
        let ready = self.signal.end() - (FRAME as f64 + 1.0) * sps;
        while let Some(s) = self
            .finder
            .next_frame(self.track, FRAME as f64 * sps, NEAR * sps)
        {
            if s.at > ready {
                if s.quality > 0.0 {
                    self.finder.found.push_front(s);
                }
                break;
            }
            self.on_frame(s, out);
        }
        self.close_assigned(now - ASSIGNED, out);
        self.signal.drop_before(ready - 2.0 * FRAME as f64 * sps);
    }

    fn finish(&mut self, out: &mut Vec<Event>) {
        self.lose(out);
        self.close_assigned(i64::MAX, out);
    }
}

#[cfg(test)]
mod tests {
    use super::super::fec::testing::*;
    use super::super::fec::ysf_code;
    use super::super::fsk::testing::*;
    use super::super::voice::testing::{calls, receive, voice};
    use super::*;

    /// Datos → bits protegidos, al revés que `Block::read`.
    fn protect(b: &Block, data: &[bool]) -> Vec<bool> {
        let mut bits = data.to_vec();
        let check = crc(b, data) ^ if b.crc_bits == 16 { 0xFFFF } else { 0 };
        bits.extend(to_bits(check, b.crc_bits));
        bits.extend([false; 4]);
        let coded = convolutional(&bits, 16, ysf_code);
        let sent: Vec<bool> = coded
            .iter()
            .enumerate()
            .filter(|(i, _)| !b.omitted.contains(&(i % b.period)))
            .map(|(_, &v)| v)
            .collect();
        let columns = sent.len() / b.row;
        let mut out = vec![false; sent.len()];
        for (i, v) in sent.iter().enumerate() {
            out[(i % b.row) * columns + i / b.row] = *v;
        }
        out
    }

    fn bits(b: &[u8]) -> Vec<bool> {
        b.iter().flat_map(|&b| to_bits(b.into(), 8)).collect()
    }

    fn frame(lich: u8, body: &[Vec<bool>]) -> Vec<f32> {
        let lich = lich | u8::from(matches!(lich & 0xF0, 0x80 | 0xB0));
        let mut all: Vec<bool> = to_bits(lich.into(), 8)
            .into_iter()
            .flat_map(|b| [b, true])
            .collect();
        all.extend(body.concat());
        all.resize(2 * (FRAME - SYNC), false);
        let mut out = symbols(SYNC_WORD, SYNC);
        let mixed = to_symbols(&all).into_iter().zip(scrambler());
        out.extend(mixed.map(|(v, flip)| if flip { -v } else { v }));
        out
    }

    fn sacch(part: u8, ran: u8, data: &[bool]) -> Vec<bool> {
        protect(&SACCH, &[bits(&[part << 6 | ran]), data.to_vec()].concat())
    }

    fn message(kind: u8, from: u16, to: u16) -> Vec<u8> {
        let mut m = vec![kind, 0, 0x20];
        m.extend(from.to_be_bytes());
        m.extend(to.to_be_bytes());
        m.extend([0, 0, 0]);
        m
    }

    /// Una llamada: comienzo, ocho tramas de voz y final.
    fn transmission() -> Vec<f32> {
        let idle = || sacch(0, 9, &bits(&[0x10, 0, 0])[..18]);
        let facch = |kind| protect(&FACCH1, &bits(&message(kind, 1234, 500)));
        let mut x = frame(0x40 | 2, &[idle(), facch(VCALL), facch(VCALL)]);
        let info = bits(&message(VCALL, 1234, 500)[..9]);
        for k in 0..8u8 {
            let part = usize::from(k % 4);
            let data = &info[part * 18..part * 18 + 18];
            x.extend(frame(
                0x40 | 2 << 4 | 3 << 2 | 2,
                &[sacch(3 - k % 4, 9, data), bits(&[k + 1; 36])],
            ));
        }
        x.extend(frame(0x40 | 2, &[idle(), facch(8), facch(8)]));
        x
    }

    fn slow_down(x: Vec<f32>) -> Vec<f32> {
        // A la mitad de velocidad: el doble de muestras.
        x.windows(2)
            .flat_map(|w| [w[0], (w[0] + w[1]) / 2.0])
            .collect()
    }

    #[test]
    fn follows_a_call_at_both_speeds() {
        for wide in [false, true] {
            let mut x = noise(9_000, 2_000.0);
            let sent = transmission();
            if wide {
                x.extend(modulate(&sent, 800.0, 250.0, 300.0));
            } else {
                x.extend(slow_down(modulate(&sent, 350.0, -150.0, 120.0)));
            }
            x.extend(noise(20_000, 2_000.0));
            let events = receive(&mut Nxdn::new(RATE, 1, wide), &x);
            let list = calls(&events);
            assert_eq!(list.len(), 1, "{list:?}");
            let c = &list[0];
            assert_eq!(
                (c.from.as_deref(), c.to.as_deref()),
                (Some("1234"), Some("500"))
            );
            assert_eq!((c.color, c.group), (Some(9), Some(true)));
            assert!(c.end.is_some());
            let expected: Vec<u8> = (1..=8).flat_map(|k| [k; 36]).collect();
            assert_eq!(voice(&events), expected);
        }
    }

    #[test]
    fn learns_who_talks_when_joining_late() {
        let sent = &transmission()[3 * FRAME + 50..];
        let x = modulate(sent, 800.0, 0.0, 200.0);
        let list = calls(&receive(&mut Nxdn::new(RATE, 1, true), &x));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].from.as_deref(), Some("1234"));
    }

    #[test]
    fn reads_the_control_channel() {
        let mut m = message(4, 77, 900);
        (m[7], m[8]) = (0x01, 0x23);
        let mut data = bits(&[5]);
        data.extend(bits(&m));
        data.resize(155, false);
        let sent = frame(2, &[protect(&CAC, &data)]).repeat(4);
        let x = modulate(&sent, 800.0, 0.0, 100.0);
        let mut n = Nxdn::new(RATE, 1, true);
        let events = receive(&mut n, &x);
        let list = calls(&events);
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].from.as_deref(), list[0].channel),
            (Some("77"), Some(0x123))
        );
        let mut out = Vec::new();
        // La última trama se lee recién ahora.
        n.push(&noise(960, 100.0), 60_000, &mut out);
        n.push(&noise(960, 100.0), 70_000, &mut out);
        assert!(calls(&out)[0].end.is_some());
    }

    #[test]
    fn noise_invents_nothing() {
        for wide in [false, true] {
            let x = noise(48_000 * 20, 2_000.0);
            assert_eq!(receive(&mut Nxdn::new(RATE, 1, wide), &x), []);
        }
    }

    /// `NXDN_DIS=archivo.dis` (salida del discriminador a 48 kHz, 16 bits), `NXDN_UNIT` (cuántos Hz es
    /// la escala completa) y `NXDN_WIDE`.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let var = |v| std::env::var(v);
        let scale: f32 = var("NXDN_UNIT").map_or(5_000.0, |v| v.parse().unwrap());
        let x = recording(&var("NXDN_DIS").unwrap(), scale / 32_768.0);
        let mut n = Nxdn::new(RATE, 0, var("NXDN_WIDE").is_ok());
        let events = receive(&mut n, &x);
        let voices = voice(&events);
        // Cuántas tramas de voz tienen bien protegidos sus bits más importantes.
        let good = voices
            .chunks(9)
            .filter(|f| {
                let b = bits(f);
                let word: Vec<bool> = (0..24)
                    .map(|i| b[if i < 18 { i * 4 } else { 1 + (i - 18) * 4 }])
                    .collect();
                super::super::fec::nearest(
                    super::super::fec::to_u32(&word),
                    12,
                    super::super::fec::golay_24_12,
                )
                .1 <= 2
            })
            .count();
        println!("voz: {} tramas, {good} buenas", voices.len() / 9);
        for e in events {
            if !matches!(e, Event::Voice { .. }) {
                println!("{e:?}");
            }
        }
    }
}
