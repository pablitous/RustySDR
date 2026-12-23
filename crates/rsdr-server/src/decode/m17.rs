//! M17: la radio digital abierta de los radioaficionados. 4FSK a 4800 símbolos por segundo, en
//! tramas de 40 ms, con la voz en Codec 2 (libre, así que se oye sin programas aparte).
//!
//! Una transmisión empieza con una trama (LSF) que dice quién habla y a quién; las de voz la
//! repiten de a seis pedazos, para quien llega tarde. Los paquetes traen mensajes cortos de texto.

use super::DigitalMode;
use super::codec::{CODEC2_1600, CODEC2_3200};
use super::fec::{golay_24_12, nearest, to_bytes, to_u32, viterbi_soft};
use super::fsk::{Finder, Signal, Sync, symbols};
use super::voice::{Event, Protocol, end_call, new_call};
use rsdr_core::protocol::CallInfo;

/// Desviación (Hz) de cada unidad.
const UNIT: f32 = 800.0;
/// Sincronismos del comienzo, de la voz y de los paquetes.
const SYNCS: [u64; 3] = [0x55F7, 0xFF5D, 0x75FF];
/// Símbolos del sincronismo y de la trama entera.
const SYNC: usize = 8;
const FRAME: usize = 192;
const MIN_MATCH: f32 = 0.92;
const MAX_MISSES: u32 = 5;

/// El código convolucional, con el bit más nuevo en el lugar 0.
const POLYS: [u32; 2] = [0b1_1001, 0b1_0111];
/// Secuencia que mezcla los bits.
const RANDOM: [u8; 46] = [
    0xD6, 0xB5, 0xE2, 0x30, 0x82, 0xFF, 0x84, 0x62, 0xBA, 0x4E, 0x96, 0x90, 0xD8, 0x98, 0xDD, 0x5D,
    0x0C, 0xC8, 0x52, 0x43, 0x91, 0x1D, 0xF8, 0x6E, 0x68, 0x2F, 0x35, 0xDA, 0x14, 0xEA, 0xCD, 0x76,
    0x19, 0x8D, 0xD5, 0x80, 0xD1, 0x33, 0x87, 0x13, 0x57, 0x18, 0x2D, 0x29, 0x78, 0xC3,
];

/// Si el bit codificado `i` no se manda, en la trama de comienzo, en las de voz y en los paquetes.
fn omitted(kind: usize, i: usize) -> bool {
    match kind {
        0 => (i % 61) % 4 == 2,
        1 => i % 12 == 11,
        _ => i % 8 == 7,
    }
}

fn place(i: usize) -> usize {
    (45 * i + 92 * i * i) % 368
}

/// Bits recibidos → datos. `total`: cuántos bits codificados son, con los que no se mandan.
fn decode(soft: &[f32], kind: usize, total: usize) -> Vec<bool> {
    let mut sent = soft.iter().copied();
    let coded: Vec<f32> = (0..total)
        .map(|i| {
            if omitted(kind, i) {
                0.0
            } else {
                sent.next().unwrap_or_default()
            }
        })
        .collect();
    let mut bits = viterbi_soft(&coded, 5, &POLYS);
    bits.truncate(bits.len() - 4);
    bits
}

fn crc(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0xFFFF, |crc, &b| {
        (0..8).fold(crc ^ u16::from(b) << 8, |c, _| {
            c << 1 ^ if c & 0x8000 != 0 { 0x5935 } else { 0 }
        })
    })
}

/// Indicativo: un número en base 40, con la primera letra en el lugar más bajo.
fn callsign(b: &[u8]) -> Option<String> {
    const LETTERS: &[u8; 40] = b" ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-/.";
    let mut v = b.iter().fold(0u64, |v, &b| v << 8 | u64::from(b));
    if v == 0 || v >= 40u64.pow(9) {
        // Vacío, reservado o «a todos».
        return None;
    }
    let mut out = String::new();
    while v > 0 {
        out.push(char::from(LETTERS[(v % 40) as usize]));
        v /= 40;
    }
    Some(out.trim().into())
}

/// Lo que anuncia la trama de comienzo.
#[derive(Clone, Debug, PartialEq)]
struct Header {
    to: Option<String>,
    from: Option<String>,
    /// Sigue voz (y no un paquete), de 3200 bits por segundo o de 1600 con datos.
    voice: Option<bool>,
    encrypted: bool,
    /// Número de acceso al canal.
    can: u8,
}

impl Header {
    fn parse(b: &[u8]) -> Option<Self> {
        if b.len() != 30 || crc(b) != 0 {
            return None;
        }
        let kind = u16::from_be_bytes([b[12], b[13]]);
        Some(Self {
            to: callsign(&b[..6]),
            from: callsign(&b[6..12]),
            voice: match (kind & 1, kind >> 1 & 3) {
                (1, 2) => Some(true),
                (1, 3) => Some(false),
                _ => None,
            },
            encrypted: kind >> 3 & 3 != 0,
            can: (kind >> 7 & 0xF) as u8,
        })
    }
}

/// Decodificador de un canal, a partir de la frecuencia instantánea en Hz.
pub struct M17 {
    signal: Signal,
    finder: Finder,
    track: Option<(Sync, u32)>,
    header: Option<Header>,
    /// Los seis pedazos de la trama de comienzo que traen las de voz.
    parts: [Option<[u8; 5]>; 6],
    packet: Vec<u8>,
    on: bool,
    call: Option<CallInfo>,
    freq: u64,
    now: i64,
}

impl M17 {
    pub fn new(rate: f64, freq: u64) -> Self {
        Self {
            signal: Signal::shaped(rate, 0.5),
            finder: Finder::new(
                SYNCS.iter().map(|&w| symbols(w, SYNC)).collect(),
                UNIT,
                MIN_MATCH,
            ),
            track: None,
            header: None,
            parts: [None; 6],
            packet: Vec::new(),
            on: false,
            call: None,
            freq,
            now: 0,
        }
    }

    fn on_frame(&mut self, mut s: Sync, out: &mut Vec<Event>) {
        if s.quality > 0.0 && s.inverted {
            // El de la voz es el del comienzo con los signos cambiados. El de los paquetes al revés es
            // el de las pruebas, que no traen nada.
            s.pattern = [1, 0, 2][s.pattern];
            s.inverted = false;
            if s.pattern == 2 {
                return;
            }
        }
        let sps = self.signal.sps;
        let expected = self
            .track
            .is_some_and(|(last, _)| (s.at - last.at - FRAME as f64 * sps).abs() < 2.0 * sps);
        let values = self
            .signal
            .track(&s, s.at + SYNC as f64 * sps, FRAME - SYNC);
        let mixed: Vec<f32> = values.iter().flat_map(|v| [-v, v.abs() - 2.0]).collect();
        let soft: Vec<f32> = (0..368)
            .map(|i| {
                let at = place(i);
                if RANDOM[at / 8] >> (7 - at % 8) & 1 == 1 {
                    -mixed[at]
                } else {
                    mixed[at]
                }
            })
            .collect();
        let kind = if s.quality > 0.0 {
            s.pattern
        } else {
            self.track.map_or(1, |t| t.0.pattern).max(1)
        };
        let good = match kind {
            0 => self.on_start(&soft, out),
            1 => self.on_stream(&soft, expected, out),
            _ => self.on_packet(&soft, expected, out),
        };
        if !good && !expected {
            // Un parecido casual.
            return;
        }
        if self.call.is_none() {
            // Terminó: lo que sigue no es la próxima trama.
            self.lose(out);
            return;
        }
        let misses = if good || s.quality > 0.0 {
            0
        } else {
            self.track.map_or(0, |t| t.1) + 1
        };
        self.track = Some((s, misses));
        if misses > MAX_MISSES {
            self.lose(out);
        }
    }

    fn signal_on(&mut self, can: Option<u8>, out: &mut Vec<Event>) {
        if !self.on || can.is_some() {
            self.on = true;
            out.push(Event::Signal {
                on: true,
                color: can.map(u16::from),
            });
        }
    }

    fn on_start(&mut self, soft: &[f32], out: &mut Vec<Event>) -> bool {
        let Some(h) = Header::parse(&to_bytes(&decode(soft, 0, 488))) else {
            return false;
        };
        end_call(&mut self.call, self.now, out);
        self.parts = [None; 6];
        self.packet.clear();
        self.signal_on(Some(h.can), out);
        self.set_header(h, out);
        true
    }

    fn set_header(&mut self, h: Header, out: &mut Vec<Event>) {
        let kind = if h.voice.is_some() { "voice" } else { "data" };
        let base = match &self.call {
            Some(c) => c.clone(),
            None => new_call(DigitalMode::M17, kind, self.freq, self.now),
        };
        let new = CallInfo {
            kind: kind.into(),
            from: h.from.clone(),
            to: h.to.clone(),
            color: Some(h.can.into()),
            encrypted: h.encrypted,
            ..base
        };
        if self.call.as_ref() != Some(&new) {
            out.push(Event::Call(new.clone()));
        }
        self.call = Some(new);
        self.header = Some(h);
    }

    fn on_stream(&mut self, soft: &[f32], expected: bool, out: &mut Vec<Event>) -> bool {
        // El pedazo de la trama de comienzo: cuatro palabras de Golay.
        let mut errors = 0;
        let mut bits = Vec::with_capacity(48);
        for word in soft[..96].chunks(24) {
            let word: Vec<bool> = word.iter().map(|&v| v > 0.0).collect();
            let (value, wrong) = nearest(to_u32(&word), 12, golay_24_12);
            errors += wrong;
            bits.extend((0..12).rev().map(|i| value >> i & 1 == 1));
        }
        // Al azar, cada palabra tiene unos tres errores.
        let good = errors <= 6;
        if !good && !expected {
            return false;
        }
        self.signal_on(None, out);
        if good {
            let b = to_bytes(&bits);
            if let (Some(part), Ok(five)) = (
                self.parts.get_mut(usize::from(b[5] >> 5)),
                b[..5].try_into(),
            ) {
                *part = Some(five);
            }
            if self.parts.iter().all(Option::is_some) {
                let all: Vec<u8> = self.parts.iter().flatten().flatten().copied().collect();
                match Header::parse(&all) {
                    // Cambió quien habla sin que se oyera el final.
                    Some(h) if self.header.as_ref().is_some_and(|old| old.from != h.from) => {
                        end_call(&mut self.call, self.now, out);
                        self.set_header(h, out);
                    }
                    Some(h) if self.header.is_none() => {
                        self.signal_on(Some(h.can), out);
                        self.set_header(h, out);
                    }
                    Some(_) => {}
                    None => self.parts = [None; 6],
                }
            }
        }
        if self.call.is_none() {
            let call = new_call(DigitalMode::M17, "voice", self.freq, self.now);
            out.push(Event::Call(call.clone()));
            self.call = Some(call);
        }
        let b = to_bytes(&decode(&soft[96..], 1, 296));
        let voice = match &self.header {
            Some(h) if h.encrypted => None,
            Some(h) => h.voice,
            // Lo más común, mientras no se sepa.
            None => Some(true),
        };
        if let (Some(call), Some(full)) = (&self.call, voice) {
            out.push(Event::Voice {
                call: call.id,
                slot: None,
                rate: if full { CODEC2_3200 } else { CODEC2_1600 },
                frames: b[2..if full { 18 } else { 10 }].to_vec(),
            });
        }
        if good && b[0] & 0x80 != 0 {
            end_call(&mut self.call, self.now, out);
            self.header = None;
            self.parts = [None; 6];
        }
        true
    }

    /// Un paquete llega de a 25 bytes; el último aviso dice cuántos valen.
    fn on_packet(&mut self, soft: &[f32], expected: bool, out: &mut Vec<Event>) -> bool {
        if !expected {
            return false;
        }
        let bits = decode(soft, 2, 420);
        let b = to_bytes(&bits[..200]);
        let last = bits[200];
        let count = usize::try_from(to_u32(&bits[201..206])).unwrap_or(0);
        if !last {
            self.packet.extend(b);
            if self.packet.len() > 850 {
                self.packet.clear();
            }
            return true;
        }
        self.packet.extend(&b[..count.min(25)]);
        let packet = std::mem::take(&mut self.packet);
        if packet.len() > 3
            && crc(&packet) == 0
            && let Some(call) = &mut self.call
        {
            // 5: mensaje de texto.
            if packet[0] == 5 {
                let text = String::from_utf8_lossy(&packet[1..packet.len() - 2]);
                call.message = Some(text.trim_end_matches('\0').trim().into());
                out.push(Event::Call(call.clone()));
            }
        }
        end_call(&mut self.call, self.now, out);
        self.header = None;
        true
    }

    fn lose(&mut self, out: &mut Vec<Event>) {
        end_call(&mut self.call, self.now, out);
        self.track = None;
        self.header = None;
        self.parts = [None; 6];
        if std::mem::take(&mut self.on) {
            out.push(Event::Signal {
                on: false,
                color: None,
            });
        }
    }
}

impl Protocol for M17 {
    fn push(&mut self, hz: &[f32], now: i64, out: &mut Vec<Event>) {
        self.now = now;
        self.signal.push(hz);
        self.finder.search(&self.signal);
        let sps = self.signal.sps;
        let ready = self.signal.end() - (FRAME as f64 + 1.0) * sps;
        while let Some(s) = self
            .finder
            .next_frame(self.track, FRAME as f64 * sps, 1.5 * sps)
        {
            if s.at > ready {
                if s.quality > 0.0 {
                    self.finder.found.push_front(s);
                }
                break;
            }
            self.on_frame(s, out);
        }
        self.signal.drop_before(ready - 2.0 * FRAME as f64 * sps);
    }

    fn finish(&mut self, out: &mut Vec<Event>) {
        self.lose(out);
    }
}

#[cfg(test)]
mod tests {
    use super::super::fec::testing::*;
    use super::super::fec::ysf_code;
    use super::super::fsk::testing::*;
    use super::super::voice::testing::{calls, receive, voice};
    use super::*;

    fn address(s: &str) -> [u8; 6] {
        let v = s.bytes().rev().fold(0u64, |v, c| {
            let letters = b" ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-/.";
            v * 40 + letters.iter().position(|&l| l == c).unwrap() as u64
        });
        v.to_be_bytes()[2..].try_into().unwrap()
    }

    fn bits(b: &[u8]) -> Vec<bool> {
        b.iter().flat_map(|&b| to_bits(b.into(), 8)).collect()
    }

    fn header(to: &str, from: &str, kind: u16) -> Vec<u8> {
        let mut b = [address(to), address(from)].concat();
        b.extend(kind.to_be_bytes());
        b.extend([0; 14]);
        b.extend(crc(&b).to_be_bytes());
        b
    }

    fn protect(kind: usize, data: &[bool]) -> Vec<bool> {
        let coded = convolutional(&[data, &[false; 4]].concat(), 16, ysf_code);
        coded
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !omitted(kind, *i))
            .map(|x| x.1)
            .collect()
    }

    fn frame(kind: usize, sent: &[bool]) -> Vec<f32> {
        assert_eq!(sent.len(), 368);
        let mut mixed = vec![false; 368];
        for (i, &b) in sent.iter().enumerate() {
            let at = place(i);
            mixed[at] = b ^ (RANDOM[at / 8] >> (7 - at % 8) & 1 == 1);
        }
        [symbols(SYNCS[kind], SYNC), to_symbols(&mixed)].concat()
    }

    fn stream(header: &[u8], number: u16, voice: u8) -> Vec<f32> {
        let part = usize::from(number % 6);
        let mut lich = header[part * 5..part * 5 + 5].to_vec();
        lich.push((part as u8) << 5);
        let mut sent: Vec<bool> = bits(&lich)
            .chunks(12)
            .flat_map(|c| to_bits(golay_24_12(to_u32(c)), 24))
            .collect();
        let mut data = number.to_be_bytes().to_vec();
        data.extend([voice; 16]);
        sent.extend(protect(1, &bits(&data)));
        frame(1, &sent)
    }

    fn transmission(kind: u16) -> Vec<f32> {
        let h = header("LU1ABC", "LW2XYZ/P", kind);
        let mut x = frame(0, &protect(0, &bits(&h)));
        for k in 0..14 {
            let last = if k == 13 { 0x8000 } else { 0 };
            x.extend(stream(&h, k | last, k as u8 + 1));
        }
        x
    }

    /// Como `modulate`, con el filtro de M17.
    fn send(syms: &[f32], center: f32, noise_hz: f32) -> Vec<f32> {
        modulate_with(syms, UNIT, center, noise_hz, 0.5)
    }

    #[test]
    fn follows_a_call() {
        let x = [
            noise(9_000, 2_000.0),
            send(&transmission(0b101 | 3 << 7), 300.0, 300.0),
            noise(20_000, 2_000.0),
        ]
        .concat();
        let events = receive(&mut M17::new(RATE, 1), &x);
        let list = calls(&events);
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].from.as_deref(), Some("LW2XYZ/P"));
        assert_eq!(list[0].to.as_deref(), Some("LU1ABC"));
        assert_eq!(list[0].color, Some(3));
        assert!(list[0].end.is_some());
        let expected: Vec<u8> = (1..=14).flat_map(|k| [k; 16]).collect();
        assert_eq!(voice(&events), expected);
    }

    #[test]
    fn learns_who_talks_when_joining_late() {
        let x = send(&transmission(0b101)[2 * FRAME + 60..], 0.0, 200.0);
        let list = calls(&receive(&mut M17::new(RATE, 1), &x));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].from.as_deref(), Some("LW2XYZ/P"));
    }

    #[test]
    fn reads_text_messages() {
        let mut packet = b"\x05Hola desde M17, probando un mensaje largo".to_vec();
        packet.extend(crc(&packet).to_be_bytes());
        let mut x = frame(0, &protect(0, &bits(&header("LU1ABC", "LW2XYZ", 0b10))));
        let count = packet.len().div_ceil(25);
        for (k, c) in packet.chunks(25).enumerate() {
            let mut all = c.to_vec();
            all.resize(25, 0);
            let mut data = bits(&all);
            data.push(k + 1 == count);
            data.extend(to_bits(if k + 1 == count { c.len() } else { k } as u32, 5));
            let sent = protect(2, &data);
            x.extend(frame(2, &sent));
        }
        x.extend([1.0; 40]);
        let list = calls(&receive(&mut M17::new(RATE, 1), &send(&x, 0.0, 200.0)));
        assert_eq!(list.len(), 1);
        assert_eq!(
            list[0].message.as_deref(),
            Some("Hola desde M17, probando un mensaje largo")
        );
        assert_eq!(list[0].kind, "data");
    }

    #[test]
    fn noise_invents_nothing() {
        let x = noise(48_000 * 20, 2_000.0);
        assert_eq!(receive(&mut M17::new(RATE, 1), &x), []);
    }

    /// Ejemplo de la especificación.
    #[test]
    fn known_values() {
        assert_eq!(crc(b"A"), 0x206E);
        assert_eq!(crc(b"123456789"), 0x772B);
        assert_eq!(
            callsign(&[0x00, 0x00, 0x00, 0x9F, 0xDD, 0x51]).as_deref(),
            Some("AB1CD")
        );
        assert_eq!(golay_24_12(1), 0x00_18EB);
        assert_eq!(golay_24_12(0x800), 0x80_0C75);
    }

    /// `M17_DIS=archivo.dis` (salida del discriminador a 48 kHz, 16 bits) y `M17_UNIT` (cuántos Hz es la
    /// escala completa).
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let scale: f32 = std::env::var("M17_UNIT").map_or(5_000.0, |v| v.parse().unwrap());
        let x = recording(&std::env::var("M17_DIS").unwrap(), scale / 32_768.0);
        let events = receive(&mut M17::new(RATE, 0), &x);
        println!("voz: {} bytes", voice(&events).len());
        for e in events {
            if !matches!(e, Event::Voice { .. }) {
                println!("{e:?}");
            }
        }
    }
}
