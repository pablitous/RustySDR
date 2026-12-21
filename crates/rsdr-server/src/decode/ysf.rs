//! YSF (System Fusion, el C4FM de Yaesu): 4FSK a 4800 símbolos por segundo, en tramas de 100 ms.
//!
//! Cada trama lleva un sincronismo, un encabezado (FICH) que dice qué contiene, y 720 bits de voz
//! y datos. Los indicativos vienen en la trama de comienzo y, en el modo normal (DN), también de
//! a uno dentro de las de voz: por eso se conocen aunque la llamada se agarre empezada.

use super::DigitalMode;
use super::codec::{AMBE2_2450, AMBE2_3600, IMBE_7200};
use super::fec::*;
use super::fsk::{Finder, Signal, Sync, symbols};
use super::voice::{Event, Protocol, end_call, new_call};
use rsdr_core::protocol::CallInfo;

/// Desviación (Hz) de cada unidad.
const UNIT: f32 = 900.0;
const SYNC_WORD: u64 = 0xD4_71C9_634D;
/// Símbolos del sincronismo, del FICH y de la trama entera.
const SYNC: usize = 20;
const FICH: usize = 100;
const FRAME: usize = 480;
const MIN_MATCH: f32 = 0.88;
/// Tramas seguidas sin sincronismo antes de dar la señal por perdida.
const MAX_MISSES: u32 = 5;

/// Encabezado de la trama.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fich {
    /// 0 = comienzo, 1 = comunicación, 2 = final.
    frame: u8,
    /// 0 = voz y datos (V/D 1), 1 = solo datos, 2 = voz y datos (V/D 2 o DN), 3 = voz ancha (VW).
    data: u8,
    number: u8,
}

impl Fich {
    fn parse(raw: &[bool]) -> Option<Self> {
        let (coded, _) = viterbi(
            &deinterleave(raw, FICH, |i| (i % 5) * 20 + i / 5),
            16,
            ysf_code,
        );
        let mut bits = Vec::with_capacity(48);
        for word in coded[..96].chunks(24) {
            let (value, errors) = nearest(to_u32(word), 12, golay_24_12);
            if errors > 3 {
                return None;
            }
            bits.extend((0..12).rev().map(|i| value >> i & 1 == 1));
        }
        let b = to_bytes(&bits);
        (crc_ccitt(&b[..4]) == u16::from_be_bytes([b[4], b[5]])).then_some(Self {
            frame: b[0] >> 6,
            data: b[2] & 3,
            number: b[1] >> 3 & 7,
        })
    }
}

/// Reordena pares de bits: el `i` de la salida es el `place(i)` de la entrada.
fn deinterleave(raw: &[bool], count: usize, place: impl Fn(usize) -> usize) -> Vec<bool> {
    (0..count)
        .flat_map(|i| [raw[2 * place(i)], raw[2 * place(i) + 1]])
        .collect()
}

/// Bytes de un canal de datos: código convolucional, CRC y blanqueo.
fn data_channel(bits: &[bool]) -> Option<Vec<u8>> {
    let (mut data, _) = viterbi(bits, 16, ysf_code);
    let len = data.len() - 4 - 16;
    let sent = to_u32(&data[len..len + 16]);
    data.truncate(len);
    if crc_ccitt(&to_bytes(&data)) as u32 != sent {
        return None;
    }
    whiten(&mut data);
    Some(to_bytes(&data))
}

/// Uno de los dos canales de datos (0 o 1) de una trama de comienzo: 20 letras.
fn header_channel(payload: &[bool], which: usize) -> Option<Vec<u8>> {
    data_channel(&deinterleave(payload, 180, |i| {
        let at = (i % 9) * 20 + i / 9;
        at / 36 * 72 + at % 36 + which * 36
    }))
}

/// El canal de datos de una trama V/D 2: 10 letras.
fn vd2_channel(payload: &[bool]) -> Option<Vec<u8>> {
    data_channel(&deinterleave(payload, 100, |i| (i % 5) * 72 + i / 5))
}

/// Trama de voz V/D 2: de 104 bits a los 49 del códec, en el orden que espera. Los más
/// importantes vienen repetidos tres veces; devuelve también cuántos de ellos no coincidían.
fn vd2_voice(raw: &[bool]) -> (Vec<u8>, u32) {
    let mut bits: Vec<bool> = (0..104).map(|k| raw[(k % 26) * 4 + k / 26]).collect();
    whiten(&mut bits);
    let mut errors = 0;
    let voted = bits[..81].chunks(3).map(|t| {
        let ones = t.iter().filter(|&&b| b).count();
        errors += u32::from(ones == 1 || ones == 2);
        ones >= 2
    });
    let data: Vec<bool> = voted.collect();
    let mut out = [false; 56];
    for (k, b) in data
        .into_iter()
        .chain(bits[81..103].iter().copied())
        .enumerate()
    {
        // Tres grupos de 18, 18 y 13 bits intercalados; el tercero se acaba antes.
        let (group, i) = (k / 18, k % 18);
        out[if i < 13 { i * 3 } else { 39 + (i - 13) * 2 } + group] = b;
    }
    (to_bytes(&out), errors)
}

/// Un indicativo de 10 letras; nada si está vacío o es «cualquiera».
fn callsign(b: &[u8]) -> Option<String> {
    let s: String = b
        .iter()
        .map(|&c| c as char)
        .filter(|c| !c.is_control())
        .collect();
    let s = s.trim();
    (!s.is_empty() && !s.chars().all(|c| c == '*')).then(|| s.to_string())
}

/// Lo que se va sabiendo de la transmisión.
#[derive(Clone, Debug, Default, PartialEq)]
struct Ids {
    to: Option<String>,
    from: Option<String>,
    down: Option<String>,
    up: Option<String>,
}

/// Decodificador de un canal, a partir de la frecuencia instantánea en Hz.
pub struct Ysf {
    signal: Signal,
    finder: Finder,
    /// Último sincronismo, y las tramas seguidas que vinieron sin él.
    track: Option<(Sync, u32)>,
    fich: Option<Fich>,
    ids: Ids,
    /// La primera trama de voz ancha después del comienzo trae menos voz.
    sub_header: bool,
    on: bool,
    call: Option<CallInfo>,
    freq: u64,
    now: i64,
    /// Bits de voz repetidos y cuántos no coincidían, para medir la recepción.
    #[cfg(test)]
    votes: (u32, u32),
}

impl Ysf {
    pub fn new(rate: f64, freq: u64) -> Self {
        Self {
            signal: Signal::new(rate),
            finder: Finder::new(vec![symbols(SYNC_WORD, SYNC)], UNIT, MIN_MATCH),
            track: None,
            fich: None,
            ids: Ids::default(),
            sub_header: false,
            on: false,
            call: None,
            freq,
            now: 0,
            #[cfg(test)]
            votes: (0, 0),
        }
    }

    /// Dónde empieza la próxima trama: donde se espera, o donde apareció un sincronismo.
    fn next_frame(&mut self) -> Option<Sync> {
        let Some((last, misses)) = self.track else {
            return self.finder.found.pop_front();
        };
        let near = 3.0 * self.signal.sps;
        let expected = last.at + FRAME as f64 * self.signal.sps;
        while let Some(&s) = self.finder.found.front() {
            if s.at > expected + near {
                break;
            }
            self.finder.found.pop_front();
            // Antes de lo esperado solo vale si ya venía mal: si no, es voz que se le parece.
            if s.at > expected - near || misses > 0 {
                return Some(s);
            }
        }
        // Todavía puede estar por aparecer.
        if self.finder.scan < expected + 2.0 * near {
            return None;
        }
        Some(Sync {
            at: expected,
            quality: 0.0,
            ..last
        })
    }

    fn on_frame(&mut self, s: Sync, out: &mut Vec<Event>) {
        let bits = self.signal.bits(&s, s.at, SYNC as i32, FRAME - SYNC);
        let (fich, payload) = bits.split_at(2 * FICH);
        let misses = match (s.quality > 0.0, &self.track) {
            (true, _) => 0,
            (false, t) => t.map_or(0, |t| t.1) + 1,
        };
        let read = Fich::parse(fich);
        if self.track.is_none() && read.is_none() {
            // Un parecido casual.
            return;
        }
        self.track = Some((s, misses));
        if misses > MAX_MISSES {
            self.lose(out);
            return;
        }
        if read.is_some() {
            self.fich = read;
            if !self.on {
                self.on = true;
                out.push(Event::Signal {
                    on: true,
                    color: None,
                });
            }
        }
        let Some(f) = self.fich else { return };
        match f.frame {
            0 => {
                // Otra transmisión: lo que se sabía era de la anterior.
                if read.is_some() && self.call.as_ref().is_some_and(|c| c.start < self.now - 500) {
                    self.end(out);
                }
                self.sub_header = true;
                if let Some(d) = header_channel(payload, 0) {
                    (self.ids.to, self.ids.from) = (callsign(&d[..10]), callsign(&d[10..]));
                }
                if let Some(d) = header_channel(payload, 1) {
                    (self.ids.down, self.ids.up) = (callsign(&d[..10]), callsign(&d[10..]));
                }
                self.update_call(f, out);
            }
            1 => {
                if f.data == 2
                    && read.is_some()
                    && let Some(d) = vd2_channel(payload)
                {
                    let name = callsign(&d);
                    match f.number {
                        0 => self.ids.to = name,
                        1 => {
                            // Cambió quien habla sin que se oyera el final.
                            if self.ids.from.is_some() && self.ids.from != name {
                                self.end(out);
                            }
                            self.ids.from = name;
                        }
                        2 => self.ids.down = name,
                        3 => self.ids.up = name,
                        _ => {}
                    }
                }
                self.update_call(f, out);
                if misses <= 1 {
                    self.on_voice(f, payload, out);
                }
            }
            2 => self.end(out),
            _ => {}
        }
    }

    fn on_voice(&mut self, f: Fich, payload: &[bool], out: &mut Vec<Event>) {
        let Some(call) = &self.call else { return };
        let first = if std::mem::take(&mut self.sub_header) && f.data == 3 {
            3
        } else {
            0
        };
        let blocks = payload.chunks(144).skip(first);
        let (rate, frames): (_, Vec<u8>) = match f.data {
            0 => (
                AMBE2_3600,
                blocks.flat_map(|b| to_bytes(&b[72..])).collect(),
            ),
            2 => {
                let frames = blocks.flat_map(|b| {
                    let (frame, _errors) = vd2_voice(&b[40..]);
                    #[cfg(test)]
                    {
                        self.votes = (self.votes.0 + 27, self.votes.1 + _errors);
                    }
                    frame
                });
                (AMBE2_2450, frames.collect())
            }
            3 => (IMBE_7200, blocks.flat_map(to_bytes).collect()),
            _ => return,
        };
        out.push(Event::Voice {
            call: call.id,
            slot: None,
            rate,
            frames,
        });
    }

    /// Empieza la llamada, o le agrega lo que se supo.
    fn update_call(&mut self, f: Fich, out: &mut Vec<Event>) {
        let kind = if f.data == 1 { "data" } else { "voice" };
        let old = self.call.take();
        let base = match &old {
            Some(c) => c.clone(),
            None => new_call(DigitalMode::Ysf, kind, self.freq, self.now),
        };
        let new = CallInfo {
            kind: kind.into(),
            from: self.ids.from.clone(),
            to: self.ids.to.clone(),
            via: self.ids.down.clone().or_else(|| self.ids.up.clone()),
            ..base
        };
        if old.as_ref() != Some(&new) {
            out.push(Event::Call(new.clone()));
        }
        self.call = Some(new);
    }

    fn end(&mut self, out: &mut Vec<Event>) {
        end_call(&mut self.call, self.now, out);
        self.ids = Ids::default();
    }

    fn lose(&mut self, out: &mut Vec<Event>) {
        self.end(out);
        self.track = None;
        self.fich = None;
        self.sub_header = false;
        if std::mem::take(&mut self.on) {
            out.push(Event::Signal {
                on: false,
                color: None,
            });
        }
    }
}

impl Protocol for Ysf {
    fn push(&mut self, hz: &[f32], now: i64, out: &mut Vec<Event>) {
        self.now = now;
        self.signal.push(hz);
        self.finder.search(&self.signal);
        let sps = self.signal.sps;
        let ready = self.signal.end() - (FRAME as f64 + 1.0) * sps;
        while let Some(s) = self.next_frame() {
            if s.at > ready {
                // Falta que llegue el resto de la trama.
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
    use super::super::fsk::testing::*;
    use super::super::voice::testing::{calls, receive, voice};
    use super::*;

    fn bytes_to_bits(b: &[u8]) -> Vec<bool> {
        b.iter().flat_map(|&b| to_bits(b as u32, 8)).collect()
    }

    /// Al revés que `deinterleave`.
    fn put(out: &mut [bool], bits: &[bool], place: impl Fn(usize) -> usize) {
        for (i, pair) in bits.chunks(2).enumerate() {
            out[2 * place(i)..2 * place(i) + 2].copy_from_slice(pair);
        }
    }

    fn fich(frame: u8, data: u8, number: u8) -> Vec<bool> {
        let mut b = vec![frame << 6, number << 3, data, 0];
        b.extend(crc_ccitt(&b).to_be_bytes());
        let mut bits: Vec<bool> = bytes_to_bits(&b)
            .chunks(12)
            .flat_map(|c| to_bits(golay_24_12(to_u32(c)), 24))
            .collect();
        bits.extend([false; 4]);
        let mut out = vec![false; 200];
        put(&mut out, &convolutional(&bits, 16, ysf_code), |i| {
            (i % 5) * 20 + i / 5
        });
        out
    }

    fn coded(text: &str) -> Vec<bool> {
        let mut bits = bytes_to_bits(text.as_bytes());
        whiten(&mut bits);
        let crc = crc_ccitt(&to_bytes(&bits));
        bits.extend(to_bits(crc as u32, 16));
        bits.extend([false; 4]);
        convolutional(&bits, 16, ysf_code)
    }

    fn frame(fich: Vec<bool>, payload: &[bool]) -> Vec<f32> {
        let mut out = symbols(SYNC_WORD, SYNC);
        out.extend(to_symbols(&fich));
        out.extend(to_symbols(payload));
        out
    }

    fn header(kind: u8, data: u8) -> Vec<f32> {
        let mut p = vec![false; 720];
        for (which, text) in ["**********LU1ABC    ", "LU9XYZ    LU9XYZ    "]
            .iter()
            .enumerate()
        {
            put(&mut p, &coded(text), |i| {
                let at = (i % 9) * 20 + i / 9;
                at / 36 * 72 + at % 36 + which * 36
            });
        }
        frame(fich(kind, data, 0), &p)
    }

    /// Trama DN con una letra repetida como voz.
    fn dn(number: u8, text: &str) -> Vec<f32> {
        let mut p = vec![false; 720];
        put(&mut p, &coded(text), |i| (i % 5) * 72 + i / 5);
        let mut bits: Vec<bool> = (0..27).flat_map(|k| [k % 2 == 0; 3]).collect();
        bits.extend([true; 23]);
        whiten(&mut bits);
        for block in p.chunks_mut(144) {
            for (k, b) in bits.iter().enumerate() {
                block[40 + (k % 26) * 4 + k / 26] = *b;
            }
        }
        frame(fich(1, 2, number), &p)
    }

    fn talk() -> Vec<f32> {
        let ids = ["**********", "LU1ABC    ", "LU9XYZ    ", "LU9XYZ    "];
        let mut s = header(0, 2);
        for k in 0..16 {
            s.extend(dn(k % 8, ids.get(k as usize % 8).unwrap_or(&"          ")));
        }
        s.extend(header(2, 2));
        s
    }

    fn hear(syms: &[f32], center: f32, noise_hz: f32) -> Vec<Event> {
        let mut hz = noise(3_000, 2_500.0);
        hz.extend(modulate(syms, UNIT, center, noise_hz));
        hz.extend(noise(2 * RATE as usize, 2_500.0));
        receive(&mut Ysf::new(RATE, 145_000_000), &hz)
    }

    #[test]
    fn follows_a_transmission() {
        for (center, noise_hz) in [(0.0, 0.0), (900.0, 900.0), (-900.0, 900.0)] {
            let events = hear(&talk(), center, noise_hz);
            let list = calls(&events);
            assert_eq!(list.len(), 1, "{list:?}");
            let c = &list[0];
            assert_eq!(c.from.as_deref(), Some("LU1ABC"));
            assert_eq!(c.to, None, "es para todos");
            assert_eq!(c.via.as_deref(), Some("LU9XYZ"));
            let took = c.end.unwrap() - c.start;
            assert!((1_600..1_800).contains(&took), "{took}");
            let v = voice(&events);
            assert_eq!(v.len(), 16 * 5 * 7);
            // La señal aparece antes y se pierde después.
            assert_eq!(
                events.first(),
                Some(&Event::Signal {
                    on: true,
                    color: None
                })
            );
            assert_eq!(
                events.last(),
                Some(&Event::Signal {
                    on: false,
                    color: None
                })
            );
        }
    }

    #[test]
    fn joins_a_transmission_already_started() {
        let s = talk();
        let events = hear(&s[FRAME * 3 + 200..], 0.0, 300.0);
        let list = calls(&events);
        assert_eq!(list.len(), 1, "{list:?}");
        assert_eq!(list[0].from.as_deref(), Some("LU1ABC"));
        assert!(!voice(&events).is_empty());
    }

    #[test]
    fn wide_voice_skips_the_sub_header() {
        let mut s = header(0, 3);
        for _ in 0..3 {
            s.extend(frame(fich(1, 3, 0), &[true; 720]));
        }
        s.extend(header(2, 3));
        let v = voice(&hear(&s, 0.0, 0.0));
        // Dos tramas la primera vez y cinco las demás.
        assert_eq!(v.len(), 12 * 18);
        assert!(v.iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn voice_bits_go_where_the_codec_expects() {
        // Lugar en la trama del códec de los bits 0, 1, 17, 18, 36 y 48.
        for (bit, place) in [(0, 0), (1, 3), (17, 47), (18, 1), (36, 2), (48, 38)] {
            let mut bits = vec![false; 104];
            if bit < 27 {
                bits[bit * 3..bit * 3 + 3].fill(true);
            } else {
                bits[81 + bit - 27] = true;
            }
            whiten(&mut bits);
            let mut raw = vec![false; 104];
            for (k, b) in bits.into_iter().enumerate() {
                raw[(k % 26) * 4 + k / 26] = b;
            }
            let (frame, errors) = vd2_voice(&raw);
            let mut want = [false; 56];
            want[place] = true;
            assert_eq!((frame, errors), (to_bytes(&want), 0), "{bit}");
        }
    }

    #[test]
    fn noise_gives_nothing() {
        let hz = noise(20 * RATE as usize, 2_500.0);
        assert_eq!(receive(&mut Ysf::new(RATE, 0), &hz), vec![]);
    }

    /// `YSF_FILE`: una grabación (ver `recording`); `YSF_SCALE`: a cuántos Hz equivale cada unidad.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let path = std::env::var("YSF_FILE").unwrap();
        let scale = std::env::var("YSF_SCALE").map_or(1.0, |s| s.parse().unwrap());
        let mut ysf = Ysf::new(RATE, 0);
        let events = receive(&mut ysf, &recording(&path, scale));
        for e in events.iter().filter(|e| !matches!(e, Event::Voice { .. })) {
            println!("{e:?}");
        }
        // Al azar, tres de cada cuatro bits repetidos no coincidirían.
        println!(
            "{} bytes de voz; {} de {} bits repetidos no coinciden",
            voice(&events).len(),
            ysf.votes.1,
            ysf.votes.0
        );
    }
}
