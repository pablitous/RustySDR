//! Demodulador AFSK 1200 baudios (Bell 202: marca 1200 Hz, espacio 2200 Hz), el de APRS en VHF,
//! y armado de tramas HDLC con verificación del CRC.
//!
//! Correlación por ventana de un bit con las dos tonalidades, recuperación del reloj con un
//! PLL digital, decodificación NRZI y quitado de bits de relleno. Como el audio de FM llega con
//! distinta inclinación según la radio que transmite (con o sin pre-énfasis), se corren varios
//! decisores con distinto peso para el tono de espacio y se descartan las tramas repetidas.

use std::f32::consts::PI;

const BAUD: f32 = 1200.0;
const MARK: f32 = 1200.0;
const SPACE: f32 = 2200.0;
/// Pesos del tono de espacio de cada decisor.
const SPACE_GAINS: [f32; 3] = [1.0, 0.5, 2.0];
/// Largo máximo de una trama AX.25 (bytes, sin contar banderas).
const MAX_FRAME: usize = 400;

pub struct AfskDemod {
    window: Vec<f32>,
    pos: usize,
    /// Tablas de seno y coseno de marca y espacio sobre la ventana.
    mark: Vec<(f32, f32)>,
    space: Vec<(f32, f32)>,
    /// Pasa-altos que quita la continua.
    hp: f32,
    slicers: Vec<Slicer>,
    step: i32,
    /// Tramas recién entregadas (para no repetir la que detectan varios decisores).
    recent: Vec<(u64, Vec<u8>)>,
    samples: u64,
}

struct Slicer {
    gain: f32,
    pll: i32,
    prev_level: bool,
    prev_bit_level: bool,
    hdlc: Hdlc,
    /// Filtro de la salida del discriminador.
    smooth: f32,
}

impl AfskDemod {
    pub fn new(rate: u32) -> Self {
        let rate = rate as f32;
        let n = (rate / BAUD).round().max(4.0) as usize;
        let table = |f: f32| {
            (0..n)
                .map(|i| {
                    let a = 2.0 * PI * f * i as f32 / rate;
                    (a.cos(), a.sin())
                })
                .collect()
        };
        Self {
            window: vec![0.0; n],
            pos: 0,
            mark: table(MARK),
            space: table(SPACE),
            hp: 0.0,
            slicers: SPACE_GAINS
                .iter()
                .map(|&gain| Slicer {
                    gain,
                    pll: 0,
                    prev_level: false,
                    prev_bit_level: false,
                    hdlc: Hdlc::new(18),
                    smooth: 0.0,
                })
                .collect(),
            step: ((BAUD / rate) as f64 * 4_294_967_296.0) as i64 as i32,
            recent: Vec::new(),
            samples: 0,
        }
    }

    /// Procesa audio (cualquier escala) y devuelve las tramas válidas, sin el CRC.
    pub fn process(&mut self, audio: &[f32]) -> Vec<Vec<u8>> {
        let mut frames = Vec::new();
        let n = self.window.len();
        for &x in audio {
            self.samples += 1;
            self.hp += (x - self.hp) * 0.02;
            self.window[self.pos] = x - self.hp;
            self.pos = (self.pos + 1) % n;

            let (mut mi, mut mq, mut si, mut sq) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for k in 0..n {
                let v = self.window[(self.pos + k) % n];
                mi += v * self.mark[k].0;
                mq += v * self.mark[k].1;
                si += v * self.space[k].0;
                sq += v * self.space[k].1;
            }
            let m = (mi * mi + mq * mq).sqrt();
            let s = (si * si + sq * sq).sqrt();
            let total = m + s + 1e-12;

            for sl in &mut self.slicers {
                let d = (m - s * sl.gain) / total;
                sl.smooth += (d - sl.smooth) * 0.35;
                if let Some(frame) = sl.sample(sl.smooth > 0.0, self.step) {
                    frames.push(frame);
                }
            }
        }
        frames.retain(|f| self.fresh(f));
        frames
    }

    /// `false` si la misma trama ya salió hace menos de medio segundo.
    fn fresh(&mut self, frame: &[u8]) -> bool {
        let now = self.samples;
        self.recent.retain(|(t, _)| now - *t < 6_000);
        if self.recent.iter().any(|(_, f)| f == frame) {
            return false;
        }
        self.recent.push((now, frame.to_vec()));
        true
    }
}

impl Slicer {
    fn sample(&mut self, level: bool, step: i32) -> Option<Vec<u8>> {
        let before = self.pll;
        self.pll = self.pll.wrapping_add(step);
        let mut out = None;
        // El reloj "da la vuelta": es el centro de un bit.
        if before > 0 && self.pll < 0 {
            // NRZI: sin cambio = 1, con cambio = 0.
            let bit = level == self.prev_bit_level;
            self.prev_bit_level = level;
            out = self.hdlc.push(bit);
        }
        // Cada transición acerca el reloj a la mitad entre bits.
        if level != self.prev_level {
            self.pll = (self.pll as f32 * 0.8) as i32;
        }
        self.prev_level = level;
        out
    }
}

/// Armado de tramas HDLC: banderas 0x7E, bits de relleno y CRC-16 (X.25). Lo usan AX.25 (APRS)
/// y AIS.
pub struct Hdlc {
    shreg: u8,
    ones: u32,
    bits: Vec<bool>,
    in_frame: bool,
    /// Largo mínimo de una trama válida, en bytes con el CRC.
    min_bytes: usize,
}

impl Hdlc {
    pub fn new(min_bytes: usize) -> Self {
        Self {
            shreg: 0,
            ones: 0,
            bits: Vec::new(),
            in_frame: false,
            min_bytes,
        }
    }

    pub fn push(&mut self, bit: bool) -> Option<Vec<u8>> {
        self.shreg = (self.shreg >> 1) | if bit { 0x80 } else { 0 };
        if self.shreg == 0x7E {
            // Bandera: lo juntado hasta ahora (menos los 7 bits de la bandera) es una trama.
            let mut out = None;
            if self.in_frame && self.bits.len() >= 7 {
                self.bits.truncate(self.bits.len() - 7);
                out = frame_from_bits(&self.bits, self.min_bytes);
            }
            self.bits.clear();
            self.in_frame = true;
            self.ones = 0;
            return out;
        }
        if bit {
            self.ones += 1;
            if self.ones >= 7 {
                // Abortado (o ruido).
                self.in_frame = false;
                self.bits.clear();
                return None;
            }
        } else {
            let stuffed = self.ones == 5;
            self.ones = 0;
            if stuffed {
                return None;
            }
        }
        if self.in_frame {
            self.bits.push(bit);
            if self.bits.len() > MAX_FRAME * 8 {
                self.in_frame = false;
                self.bits.clear();
            }
        }
        None
    }
}

fn frame_from_bits(bits: &[bool], min_bytes: usize) -> Option<Vec<u8>> {
    if !bits.len().is_multiple_of(8) || bits.len() < min_bytes.max(3) * 8 {
        return None;
    }
    let bytes: Vec<u8> = bits
        .chunks(8)
        .map(|c| {
            c.iter()
                .enumerate()
                .fold(0u8, |acc, (i, &b)| acc | (u8::from(b) << i))
        })
        .collect();
    let (data, fcs) = bytes.split_at(bytes.len() - 2);
    (crc16(data) == u16::from_le_bytes([fcs[0], fcs[1]])).then(|| data.to_vec())
}

/// CRC-16 de AX.25 (CCITT reflejado, inicio 0xFFFF, complemento al final).
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0x8408
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Modulador AFSK (para las pruebas): banderas, trama con CRC y relleno, NRZI.
#[cfg(test)]
pub fn modulate(frame: &[u8], rate: u32, flags: usize) -> Vec<f32> {
    let mut data = frame.to_vec();
    data.extend_from_slice(&crc16(frame).to_le_bytes());
    let mut bits = Vec::new();
    let flag = |bits: &mut Vec<bool>| (0..8).for_each(|i| bits.push((0x7Eu8 >> i) & 1 == 1));
    for _ in 0..flags {
        flag(&mut bits);
    }
    let mut ones = 0;
    for b in data {
        for i in 0..8 {
            let bit = (b >> i) & 1 == 1;
            bits.push(bit);
            if bit {
                ones += 1;
                if ones == 5 {
                    bits.push(false);
                    ones = 0;
                }
            } else {
                ones = 0;
            }
        }
    }
    for _ in 0..3 {
        flag(&mut bits);
    }
    let mut out = Vec::new();
    let (mut tone_high, mut phase, mut t) = (false, 0.0f32, 0.0f32);
    let spb = rate as f32 / BAUD;
    for (i, bit) in bits.into_iter().enumerate() {
        if !bit {
            tone_high = !tone_high;
        }
        let f = if tone_high { SPACE } else { MARK };
        while t < (i + 1) as f32 * spb {
            phase += 2.0 * PI * f / rate as f32;
            out.push(phase.sin());
            t += 1.0;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Vec<u8> {
        // LU1ABC-9 > APRS,WIDE1-1 : !3436.00S/05822.00W>Prueba
        let mut f = Vec::new();
        for (call, ssid, last) in [("APRS", 0, false), ("LU1ABC", 9, false), ("WIDE1", 1, true)] {
            let mut c = format!("{call:<6}").into_bytes();
            c.iter_mut().for_each(|b| *b <<= 1);
            f.extend(c);
            f.push(0x60 | (ssid << 1) | u8::from(last));
        }
        f.extend([0x03, 0xF0]);
        f.extend(b"!3436.00S/05822.00W>Prueba");
        f
    }

    #[test]
    fn crc_matches_reference() {
        assert_eq!(crc16(b"123456789"), 0x906E);
    }

    #[test]
    fn decodes_clean_and_noisy_signal() {
        let f = frame();
        for (tilt, noise) in [(1.0f32, 0.0f32), (0.5, 0.3), (2.0, 0.3)] {
            let mut audio = vec![0.0; 3000];
            let sig = modulate(&f, 12_000, 30);
            // Inclinación: el tono de espacio más fuerte o más débil que el de marca.
            let mut prev = 0.0;
            let mut seed = 1u32;
            for x in sig {
                let hi = x - prev * 0.8;
                prev = x;
                let y = x * (2.0 - tilt).max(0.2) * 0.5 + hi * (tilt - 0.5).max(0.0) * 0.5;
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let n = ((seed >> 16) as f32 / 32_768.0 - 1.0) * noise;
                audio.push(y + n);
            }
            audio.extend(vec![0.0; 3000]);
            let mut d = AfskDemod::new(12_000);
            let frames: Vec<_> = audio.chunks(240).flat_map(|c| d.process(c)).collect();
            assert_eq!(frames, vec![f.clone()], "inclinación {tilt}, ruido {noise}");
        }
    }
}

/// Cuenta tramas en un WAV de 16 bits mono: `RSDR_AFSK_WAV=archivo.wav cargo test afsk_wav -- --ignored`.
#[cfg(test)]
#[test]
#[ignore]
fn afsk_wav() {
    let path = std::env::var("RSDR_AFSK_WAV").expect("RSDR_AFSK_WAV");
    let b = std::fs::read(path).unwrap();
    let rate = u32::from_le_bytes([b[24], b[25], b[26], b[27]]);
    let audio: Vec<f32> = b[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
        .collect();
    let mut d = AfskDemod::new(rate);
    let mut n = 0;
    for c in audio.chunks(240) {
        for f in d.process(c) {
            n += 1;
            if let Some(m) = super::aprs::to_decoded(&f, 0, 144_930_000) {
                println!("{}\n  {}", m.msg, serde_json::to_string(&m).unwrap());
            }
        }
    }
    println!("TRAMAS {n}");
}
