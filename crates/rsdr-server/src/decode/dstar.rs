//! D-Star (la voz digital de Icom): GMSK a 4800 bits por segundo.
//!
//! Una transmisión empieza con un encabezado protegido, con los indicativos, y sigue en tramas de
//! 20 ms: 72 bits de voz y 24 de datos lentos. Una de cada 21 lleva un sincronismo en los datos;
//! las demás, un mensaje corto y los mismos indicativos: por eso se conocen aunque la llamada se
//! agarre empezada.

use super::DigitalMode;
use super::afsk::crc16;
use super::codec::AMBE_3600;
use super::fec::*;
use super::fsk::{BAUD, Finder, Signal, Sync, two_level};
use super::voice::{Event, Protocol, end_call, new_call};
use rsdr_core::protocol::CallInfo;

/// Desviación normal (Hz) de los bits que se alternan, ya filtrados.
const UNIT: f32 = 900.0;
const MIN_MATCH: f32 = 0.9;
/// Bits de los sincronismos y de los datos de cada trama.
const SYNC: usize = 24;
/// Final de los bits alternados del comienzo, y sincronismo del encabezado.
const HEADER_SYNC: u64 = 0b0101_0101_0111_0110_0101_0000;
const VOICE_SYNC: u64 = 0b1010_1010_1011_0100_0110_1000;
/// Lo distintivo del final de la transmisión: los bits 24 a 47 (antes, solo alternados).
const END: u64 = 0b1010_1010_0001_0011_0101_1110;
const HEADER: usize = 660;
const VOICE: usize = 72;
const FRAME: usize = VOICE + SYNC;
/// Tramas de un sincronismo al siguiente.
const FRAMES: usize = 21;
/// Sincronismos seguidos sin aparecer antes de dar la señal por perdida.
const MAX_MISSES: u32 = 2;

fn differences(bits: &[bool], word: u64) -> u32 {
    (to_u32(bits) ^ word as u32).count_ones()
}

/// Bytes que van con el bit menos importante primero.
fn lsb_bytes(bits: &[bool]) -> Vec<u8> {
    to_bytes(bits).into_iter().map(u8::reverse_bits).collect()
}

/// Quita (o pone) la secuencia seudoaleatoria, de 7 bits.
fn scramble(bits: &mut [bool]) {
    let mut register = 0x7Fu8;
    for b in bits {
        let x = (register ^ register >> 3) & 1;
        *b ^= x == 1;
        register = register >> 1 | x << 6;
    }
}

/// Lugar en el aire del bit `i` del encabezado.
const fn header_place(i: usize) -> usize {
    let (k, row) = (i / 24, i % 24);
    if row < 12 {
        row * 28 + k
    } else {
        12 + row * 27 + k
    }
}

fn convolve(state: usize, bit: bool) -> [bool; 2] {
    let (d1, d2) = (state & 1 == 1, state & 2 == 2);
    [bit ^ d1 ^ d2, bit ^ d2]
}

/// Encabezado: marcas, repetidores, destino y origen.
#[derive(Clone, Debug, Default, PartialEq)]
struct Header {
    urgent: bool,
    from: Option<String>,
    to: Option<String>,
    via: Option<String>,
}

impl Header {
    /// Del encabezado del comienzo, con su corrección de errores.
    fn from_air(raw: &[bool]) -> Option<Self> {
        let mut bits = raw.to_vec();
        scramble(&mut bits);
        let coded: Vec<bool> = (0..HEADER).map(|i| bits[header_place(i)]).collect();
        let (data, _) = viterbi(&coded, 4, convolve);
        Self::parse(&lsb_bytes(&data[..328]))
    }

    /// De los 41 bytes, con su CRC.
    fn parse(b: &[u8]) -> Option<Self> {
        if crc16(&b[..39]) != u16::from_le_bytes([b[39], b[40]]) {
            return None;
        }
        let name = |range: std::ops::Range<usize>| {
            let s: String = b[range]
                .iter()
                .map(|&c| {
                    if (0x20..0x7F).contains(&c) {
                        c as char
                    } else {
                        ' '
                    }
                })
                .collect();
            // Dentro del indicativo, los espacios separan el módulo: `LU1ABC B`.
            let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
            (!s.is_empty()).then_some(s)
        };
        let repeater = |range| name(range).filter(|s| s != "DIRECT");
        Some(Self {
            urgent: b[0] & 0x08 != 0,
            from: match (name(27..35), name(35..39)) {
                (Some(call), Some(more)) => Some(format!("{call}/{more}")),
                (call, _) => call,
            },
            to: name(19..27).filter(|s| s != "CQCQCQ"),
            via: repeater(11..19).or_else(|| repeater(3..11)),
        })
    }
}

/// Datos lentos: de a dos tramas, un byte que dice qué son y cinco de contenido.
#[derive(Default)]
struct SlowData {
    half: Option<Vec<u8>>,
    header: Vec<u8>,
    message: [u8; 20],
    /// Qué cuartos del mensaje llegaron.
    parts: u8,
}

/// Lo que se completó con una trama.
#[derive(Debug, PartialEq)]
enum Slow {
    Header(Header),
    Message(String),
}

impl SlowData {
    fn push(&mut self, raw: &[bool]) -> Option<Slow> {
        let mut bits = raw.to_vec();
        scramble(&mut bits);
        let bytes = lsb_bytes(&bits);
        let Some(mut block) = self.half.take() else {
            self.half = Some(bytes);
            return None;
        };
        block.extend(bytes);
        let n = usize::from(block[0] & 15);
        match block[0] >> 4 {
            4 if n < 4 => {
                self.message[n * 5..][..5].copy_from_slice(&block[1..]);
                self.parts |= 1 << n;
                if self.parts != 15 {
                    return None;
                }
                self.parts = 0;
                // No tiene comprobación: con algo que no es una letra, llegó mal.
                if self.message.iter().any(|c| !(0x20..0x7F).contains(c)) {
                    return None;
                }
                let text = String::from_utf8_lossy(&self.message).trim().to_string();
                (!text.is_empty()).then_some(Slow::Message(text))
            }
            5 if (1..=5).contains(&n) => {
                self.header.extend(&block[1..=n]);
                if self.header.len() < 41 {
                    return None;
                }
                let header = std::mem::take(&mut self.header);
                Header::parse(&header).map(Slow::Header)
            }
            _ => None,
        }
    }
}

/// Transmisión en curso.
struct Track {
    /// Dónde empiezan los datos de la próxima trama, y cómo se leen los bits.
    sync: Sync,
    /// Cuántas tramas pasaron desde el sincronismo.
    frame: usize,
    misses: u32,
    /// Sincronismos que aparecieron donde tocaba. Con dos ya no es un parecido casual; el
    /// encabezado, que tiene su comprobación, vale por los dos.
    seen: u32,
}

impl Track {
    fn sure(&self) -> bool {
        self.seen >= 2
    }
}

/// Decodificador de un canal, a partir de la frecuencia instantánea en Hz.
pub struct Dstar {
    signal: Signal,
    finder: Finder,
    track: Option<Track>,
    slow: SlowData,
    header: Header,
    message: Option<String>,
    call: Option<CallInfo>,
    freq: u64,
    now: i64,
}

impl Dstar {
    pub fn new(rate: f64, freq: u64) -> Self {
        let patterns = vec![two_level(HEADER_SYNC, SYNC), two_level(VOICE_SYNC, SYNC)];
        Self {
            signal: Signal::two_level(rate, BAUD),
            finder: Finder::new(patterns, UNIT, MIN_MATCH),
            track: None,
            slow: SlowData::default(),
            header: Header::default(),
            message: None,
            call: None,
            freq,
            now: 0,
        }
    }

    fn has(&self, at: f64, bits: usize) -> bool {
        at + (bits as f64 + 1.0) * self.signal.sps < self.signal.end()
    }

    /// Procesa los sincronismos que tocan antes de la próxima trama. `false` si hay que esperar.
    fn syncs(&mut self, out: &mut Vec<Event>) -> bool {
        let near = 3.0 * self.signal.sps;
        while let Some(&s) = self.finder.found.front() {
            if self.track.as_ref().is_some_and(|t| s.at > t.sync.at + near) {
                break;
            }
            if s.pattern == 0 {
                if !self.has(s.at, SYNC + HEADER) {
                    return false;
                }
                let raw = self.signal.binary(&s, s.at, SYNC as i32, HEADER);
                if let Some(h) = Header::from_air(&raw) {
                    self.end(out);
                    self.header = h;
                    let data = (SYNC + HEADER + VOICE) as f64 * self.signal.sps;
                    self.start(
                        Sync {
                            at: s.at + data,
                            ..s
                        },
                        2,
                    );
                    self.begin(out);
                }
            } else {
                match &mut self.track {
                    Some(t) if t.frame == 0 && s.at > t.sync.at - near => t.sync = s,
                    // Fuera de lugar solo vale si ya venía mal: si no, es voz que se le parece.
                    Some(t) if t.sure() && t.misses > 0 => (t.sync, t.frame) = (s, 0),
                    Some(t) if t.sure() => {}
                    _ => self.start(s, 0),
                }
            }
            self.finder.found.pop_front();
        }
        true
    }

    fn start(&mut self, sync: Sync, seen: u32) {
        self.track = Some(Track {
            sync,
            frame: 0,
            misses: 0,
            seen,
        });
        self.slow = SlowData::default();
    }

    /// La señal es segura: la muestra y empieza la llamada.
    fn begin(&mut self, out: &mut Vec<Event>) {
        out.push(Event::Signal {
            on: true,
            color: None,
        });
        self.update_call(out);
    }

    /// Una trama de voz con sus datos.
    fn on_frame(&mut self, out: &mut Vec<Event>) {
        let Some(t) = &mut self.track else { return };
        let s = t.sync;
        // Los datos, y lo que sigue por si es el final.
        let data = self.signal.binary(&s, s.at, 0, 2 * SYNC);
        let voice = self.signal.binary(&s, s.at, -(VOICE as i32), VOICE);
        let (data, after) = data.split_at(SYNC);
        let frame = t.frame;
        t.sync.at += FRAME as f64 * self.signal.sps;
        t.frame = (frame + 1) % FRAMES;
        let mut confirmed = false;
        if frame == 0 {
            if differences(data, VOICE_SYNC) <= 4 {
                t.misses = 0;
                t.seen += 1;
                confirmed = t.seen == 2;
            } else {
                t.misses += 1;
            }
            if t.misses > MAX_MISSES || t.misses > 0 && !t.sure() {
                self.lose(out);
                return;
            }
        }
        let (sure, good) = (t.sure(), t.misses == 0);
        if confirmed {
            self.begin(out);
        }
        if sure
            && good
            && let Some(call) = &self.call
        {
            out.push(Event::Voice {
                call: call.id,
                slot: None,
                rate: AMBE_3600,
                frames: lsb_bytes(&voice),
            });
        }
        // Hay repetidores que mandan solo la segunda parte del final.
        if differences(after, END) <= 1 && differences(data, 0xAA_AAAA) <= 3
            || differences(data, END) <= 1
        {
            self.lose(out);
        } else if frame == 0 {
            // Cada tanda empieza de nuevo con el sincronismo.
            self.slow = SlowData::default();
        } else if good {
            match self.slow.push(data) {
                Some(Slow::Header(h)) => self.header = h,
                Some(Slow::Message(m)) => self.message = Some(m),
                None => return,
            }
            if sure {
                self.update_call(out);
            }
        }
    }

    /// Empieza la llamada, o le agrega lo que se supo.
    fn update_call(&mut self, out: &mut Vec<Event>) {
        let old = self.call.take();
        let base = match &old {
            Some(c) => c.clone(),
            None => new_call(DigitalMode::Dstar, "voice", self.freq, self.now),
        };
        let new = CallInfo {
            from: self.header.from.clone(),
            to: self.header.to.clone(),
            via: self.header.via.clone(),
            emergency: self.header.urgent,
            message: self.message.clone(),
            ..base
        };
        if old.as_ref() != Some(&new) {
            out.push(Event::Call(new.clone()));
        }
        self.call = Some(new);
    }

    fn end(&mut self, out: &mut Vec<Event>) {
        end_call(&mut self.call, self.now, out);
        self.header = Header::default();
        self.message = None;
    }

    fn lose(&mut self, out: &mut Vec<Event>) {
        self.end(out);
        if self.track.take().is_some_and(|t| t.sure()) {
            out.push(Event::Signal {
                on: false,
                color: None,
            });
        }
    }
}

impl Protocol for Dstar {
    fn push(&mut self, hz: &[f32], now: i64, out: &mut Vec<Event>) {
        self.now = now;
        self.signal.push(hz);
        self.finder.search(&self.signal);
        while self.syncs(out) {
            match &self.track {
                Some(t) if self.has(t.sync.at, 2 * SYNC + 4) => self.on_frame(out),
                _ => break,
            }
        }
        // Lo más viejo que puede hacer falta: un encabezado entero, o la voz de antes de los datos.
        let keep = (SYNC + HEADER + 2 * FRAME) as f64 * self.signal.sps;
        self.signal.drop_before(self.signal.end() - keep);
    }

    fn finish(&mut self, out: &mut Vec<Event>) {
        self.lose(out);
    }
}

#[cfg(test)]
mod tests {
    use super::super::fec::testing::*;
    use super::super::fsk::testing::*;
    use super::super::voice::testing::{calls, receive, voice};
    use super::*;

    fn lsb_bits(b: &[u8]) -> Vec<bool> {
        b.iter()
            .flat_map(|&b| to_bits(b.reverse_bits() as u32, 8))
            .collect()
    }

    fn word(w: u64) -> Vec<bool> {
        to_bits(w as u32, SYNC)
    }

    fn header_bytes(to: &str) -> Vec<u8> {
        let mut b = vec![0u8; 3];
        for s in ["LU9XYZ G", "LU9XYZ B", to, "LU1ABC  ", "ID51"] {
            b.extend(s.as_bytes());
        }
        b.extend(crc16(&b).to_le_bytes());
        assert_eq!(b.len(), 41);
        b
    }

    fn header(to: &str) -> Vec<bool> {
        let mut data = lsb_bits(&header_bytes(to));
        data.extend([false; 2]);
        let mut air = vec![false; HEADER];
        for (i, b) in convolutional(&data, 4, convolve).into_iter().enumerate() {
            air[header_place(i)] = b;
        }
        scramble(&mut air);
        let mut out: Vec<bool> = (0..56).map(|i| i % 2 == 1).collect();
        out.extend(word(HEADER_SYNC));
        out.extend(air);
        out
    }

    /// Tramas de voz, con el mensaje y el encabezado en los datos lentos (una tanda cada uno).
    fn speech(frames: usize) -> Vec<bool> {
        let mut slow = [vec![0u8; 60], vec![0u8; 60]];
        for (i, c) in b"HOLA DESDE CORDOBA  ".chunks(5).enumerate() {
            slow[0][i * 6] = 0x40 | i as u8;
            slow[0][i * 6 + 1..][..5].copy_from_slice(c);
        }
        for (i, c) in header_bytes("CQCQCQ  ").chunks(5).enumerate() {
            slow[1][i * 6] = 0x50 | c.len() as u8;
            slow[1][i * 6 + 1..][..c.len()].copy_from_slice(c);
        }
        let mut out = Vec::new();
        for k in 0..frames {
            out.extend(lsb_bits(&[k as u8; 9]));
            if k % FRAMES == 0 {
                out.extend(word(VOICE_SYNC));
            } else {
                let at = (k % FRAMES - 1) * 3;
                let mut bits = lsb_bits(&slow[k / FRAMES % 2][at..at + 3]);
                scramble(&mut bits);
                out.extend(bits);
            }
        }
        out
    }

    fn finish(mut bits: Vec<bool>) -> Vec<bool> {
        let n = bits.len() - SYNC;
        bits.truncate(n);
        bits.extend(word(0xAA_AAAA));
        bits.extend(word(END));
        bits
    }

    fn hear(bits: &[bool], center: f32, noise_hz: f32) -> Vec<Event> {
        let mut hz = noise(3_000, 2_500.0);
        hz.extend(gmsk(bits, center, noise_hz));
        hz.extend(noise(2 * RATE as usize, 2_500.0));
        receive(&mut Dstar::new(RATE, 145_000_000), &hz)
    }

    #[test]
    fn follows_a_transmission() {
        for (center, noise_hz) in [(0.0, 0.0), (900.0, 700.0), (-900.0, 700.0)] {
            let mut bits = header("CQCQCQ  ");
            bits.extend(finish(speech(80)));
            let events = hear(&bits, center, noise_hz);
            let list = calls(&events);
            assert_eq!(list.len(), 1, "{list:?}");
            let c = &list[0];
            assert_eq!(c.from.as_deref(), Some("LU1ABC/ID51"));
            assert_eq!(c.to, None, "es para todos");
            assert_eq!(c.via.as_deref(), Some("LU9XYZ B"));
            assert_eq!(c.message.as_deref(), Some("HOLA DESDE CORDOBA"));
            let took = c.end.unwrap() - c.start;
            assert!((1_550..1_650).contains(&took), "{took}");
            let v = voice(&events);
            assert_eq!(v.len(), 80 * 9);
            if noise_hz == 0.0 {
                assert!(v.chunks(9).enumerate().all(|(k, f)| f == [k as u8; 9]));
            }
            assert!(matches!(events[0], Event::Signal { on: true, .. }));
            assert!(matches!(
                events.last(),
                Some(Event::Signal { on: false, .. })
            ));
        }
    }

    #[test]
    fn joins_a_transmission_already_started() {
        let s = finish(speech(100));
        let list = calls(&hear(&s[FRAME * 5 + 40..], 0.0, 300.0));
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].from.as_deref(), Some("LU1ABC/ID51"));
        assert_eq!(list[0].message.as_deref(), Some("HOLA DESDE CORDOBA"));
    }

    #[test]
    fn a_new_header_starts_another_call() {
        // A la primera le falta el final.
        let mut bits = header("CQCQCQ  ");
        bits.extend(speech(50));
        bits.extend(header("LU2DEF  "));
        bits.extend(finish(speech(30)));
        let list = calls(&hear(&bits, 0.0, 300.0));
        assert_eq!(list.len(), 2, "{list:?}");
        assert_eq!(list[1].to.as_deref(), Some("LU2DEF"));
        assert!(list.iter().all(|c| c.end.is_some()));
    }

    #[test]
    fn a_lost_signal_ends_the_call() {
        let mut bits = header("CQCQCQ  ");
        bits.extend(speech(50));
        let list = calls(&hear(&bits, 0.0, 300.0));
        assert_eq!(list.len(), 1);
        assert!(list[0].end.is_some());
    }

    #[test]
    fn noise_gives_nothing() {
        let hz = noise(20 * RATE as usize, 2_500.0);
        assert_eq!(receive(&mut Dstar::new(RATE, 0), &hz), vec![]);
    }

    /// Bits de la trama del códec con su primera palabra Golay, del más importante al último.
    const GOLAY: [usize; 24] = [
        7, 1, 11, 21, 31, 25, 35, 45, 55, 49, 59, 69, 6, 0, 10, 20, 30, 24, 34, 44, 54, 48, 58, 68,
    ];

    /// `DSTAR_FILE`: una grabación (ver `recording`); `DSTAR_SCALE`: a cuántos Hz equivale cada unidad.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let path = std::env::var("DSTAR_FILE").unwrap();
        let scale = std::env::var("DSTAR_SCALE").map_or(1.0, |s| s.parse().unwrap());
        let events = receive(&mut Dstar::new(RATE, 0), &recording(&path, scale));
        for e in events.iter().filter(|e| !matches!(e, Event::Voice { .. })) {
            println!("{e:?}");
        }
        let v = voice(&events);
        let errors: u32 = v
            .chunks(9)
            .map(|f| {
                let bits = lsb_bits(f);
                let w: Vec<bool> = GOLAY.iter().map(|&i| bits[i]).collect();
                nearest(to_u32(&w), 12, golay_24_12).1
            })
            .sum();
        let frames = v.len() / 9;
        // Al azar serían unos 3,4 por trama.
        println!(
            "{frames} tramas de voz, {:.2} errores por trama",
            errors as f32 / frames.max(1) as f32
        );
    }
}
