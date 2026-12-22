//! UAT: los aviones en 978 MHz, que solo se usa en Estados Unidos. Es FSK de dos tonos a 1,04 Mbit/s,
//! con un sincronismo de 36 bits y el mensaje protegido con Reed-Solomon.

use crate::fir::{ComplexFir, complex_bandpass};
use crate::rs;
use num_complex::Complex32;
use std::f32::consts::TAU;

const BAUD: f64 = 1_041_667.0;
/// Mínimo de muestras por segundo.
pub const MIN_RATE: f64 = 2_000_000.0;
const SYNC: u64 = 0xE_ACDD_A4E2;
const SYNC_BITS: usize = 36;
const MAX_ERRORS: u32 = 5;
/// Lugares por bit en los que se busca.
const STEPS: usize = 3;
/// Bytes de datos y totales de un mensaje largo y de uno corto.
const LONG: (usize, usize) = (34, 48);
const SHORT: (usize, usize) = (18, 30);
/// Desviación (Hz).
const DEVIATION: f32 = 312_500.0;

/// Un mensaje, ya corregido: 18 bytes o 34.
#[derive(Clone, Debug, PartialEq)]
pub struct UatFrame {
    pub bytes: Vec<u8>,
    /// Nivel (dBFS).
    pub level: f32,
}

pub struct Uat {
    filter: ComplexFir,
    /// Muestras por bit.
    spb: f64,
    x: Vec<Complex32>,
    /// Fase acumulada: `phase[i]` es la de `x[i]`.
    phase: Vec<f32>,
    /// Próximo lugar donde buscar.
    at: f64,
    /// Últimos bits, en cada uno de los lugares de un bit.
    shift: [u64; STEPS],
    step: usize,
}

impl Uat {
    pub fn new(rate: f64) -> Self {
        let taps = complex_bandpass(rate as f32, -650_000.0, 650_000.0, 700_000.0);
        Self {
            filter: ComplexFir::new(taps),
            spb: rate / BAUD,
            x: vec![Complex32::new(1.0, 0.0)],
            phase: vec![0.0],
            at: 0.0,
            shift: [0; STEPS],
            step: 0,
        }
    }

    pub fn process(&mut self, iq: &[Complex32], out: &mut Vec<UatFrame>) {
        let old = self.x.len();
        self.x.extend_from_slice(iq);
        self.filter.process_in_place(&mut self.x[old..]);
        for i in old..self.x.len() {
            let turn = (self.x[i] * self.x[i - 1].conj()).arg();
            self.phase.push(self.phase[i - 1] + turn);
        }
        let step = self.spb / STEPS as f64;
        // Tiene que entrar un mensaje largo después de donde se busca.
        let room = (8 * LONG.1 + 2) as f64 * self.spb + 2.0;
        let end = self.phase.len() as f64 - room;
        while self.at < end {
            let bit = self.turn(self.at) > 0.0;
            let s = &mut self.shift[self.step];
            *s = (*s << 1 | u64::from(bit)) & ((1 << SYNC_BITS) - 1);
            let found = (*s ^ SYNC).count_ones() <= MAX_ERRORS;
            self.step = (self.step + 1) % STEPS;
            self.at += step;
            if found {
                let first = self.at - step - (SYNC_BITS - 1) as f64 * self.spb;
                if let Some((frame, bits)) = self.read(first) {
                    out.push(frame);
                    self.at = first + (SYNC_BITS + bits) as f64 * self.spb;
                    self.shift = [0; STEPS];
                }
            }
        }
        // Se guarda lo que puede hacer falta para releer el sincronismo.
        let keep = (self.at - (SYNC_BITS + 2) as f64 * self.spb).max(0.0) as usize;
        if keep > 0 {
            self.x.drain(..keep);
            self.phase.drain(..keep);
            self.at -= keep as f64;
            // Si no, la cuenta crece y pierde precisión.
            let base = (self.phase[0] / TAU).round() * TAU;
            self.phase.iter_mut().for_each(|p| *p -= base);
        }
    }

    /// Fase en cualquier lugar.
    fn value(&self, at: f64) -> f32 {
        let (i, f) = (at as usize, at.fract() as f32);
        self.phase[i] + (self.phase[i + 1] - self.phase[i]) * f
    }

    /// Lo que gira durante un bit, sin los bordes: ahí se mezcla con el de al lado.
    fn turn(&self, at: f64) -> f32 {
        self.value(at + 0.85 * self.spb) - self.value(at + 0.15 * self.spb)
    }

    /// Lee un mensaje. También devuelve cuántos bits ocupa después del sincronismo.
    fn read(&self, first: f64) -> Option<(UatFrame, usize)> {
        // Se elige el momento en el que mejor se distingue el sincronismo.
        let (mut best, mut start, mut center) = (0.0, first, 0.0);
        for k in -4i32..=4 {
            let at = first + f64::from(k) * self.spb / 8.0;
            if at < 0.0 {
                continue;
            }
            let (mut one, mut zero) = (0.0, 0.0);
            for i in 0..SYNC_BITS {
                let v = self.turn(at + i as f64 * self.spb);
                if SYNC >> (SYNC_BITS - 1 - i) & 1 == 1 {
                    one += v;
                } else {
                    zero += v;
                }
            }
            // El sincronismo tiene tantos unos como ceros.
            let half = SYNC_BITS as f32 / 2.0;
            if one - zero > best {
                (best, start, center) = (one - zero, at, (one + zero) / (2.0 * half));
            }
        }
        // Al menos un tercio de la desviación normal.
        let expected = TAU * DEVIATION * 0.7 / BAUD as f32 * SYNC_BITS as f32;
        if best < expected / 3.0 {
            return None;
        }
        let data = start + SYNC_BITS as f64 * self.spb;
        let bytes: Vec<u8> = (0..LONG.1)
            .map(|k| {
                (0..8).fold(0, |v, i| {
                    let at = data + (8 * k + i) as f64 * self.spb;
                    v << 1 | u8::from(self.turn(at) > center)
                })
            })
            .collect();
        let fixed = |(len, total): (usize, usize)| {
            let mut block = [0; rs::N];
            let pad = rs::N - total;
            block[pad..].copy_from_slice(&bytes[..total]);
            rs::AVIATION.correct(&mut block, total - len, 0)?;
            // Los ceros de relleno no pueden haber cambiado.
            (block[..pad].iter().all(|&b| b == 0)).then(|| block[pad..pad + len].to_vec())
        };
        // El tipo 0 es el corto.
        let bytes = fixed(LONG)
            .filter(|b| b[0] >> 3 != 0)
            .or_else(|| fixed(SHORT).filter(|b| b[0] >> 3 == 0))?;
        let bits = 8 * if bytes.len() == LONG.0 {
            LONG.1
        } else {
            SHORT.1
        };
        let from = data as usize;
        let to = (data + bits as f64 * self.spb) as usize;
        let power: f32 = self.x[from..to].iter().map(|z| z.norm_sqr()).sum();
        let level = 10.0 * (power / (to - from) as f32 + 1e-12).log10();
        Some((UatFrame { bytes, level }, bits))
    }
}

/// Señal de un mensaje de 18 o 34 bytes, para las pruebas.
#[doc(hidden)]
pub fn modulate(bytes: &[u8], rate: f64, drift: f32) -> Vec<Complex32> {
    let total = if bytes.len() == LONG.0 {
        LONG.1
    } else {
        SHORT.1
    };
    let mut block = [0; rs::N];
    let pad = rs::N - total;
    block[pad..pad + bytes.len()].copy_from_slice(bytes);
    rs::AVIATION.encode(&mut block, total - bytes.len());
    let mut bits: Vec<bool> = (0..SYNC_BITS).rev().map(|i| SYNC >> i & 1 == 1).collect();
    bits.extend(
        block[pad..]
            .iter()
            .flat_map(|b| (0..8).rev().map(move |i| b >> i & 1 == 1)),
    );
    let mut phase = 0.0f32;
    (0..(bits.len() as f64 * rate / BAUD) as usize)
        .map(|n| {
            let bit = bits[(n as f64 * BAUD / rate) as usize];
            let hz = drift + if bit { DEVIATION } else { -DEVIATION };
            phase = (phase + TAU * hz / rate as f32) % TAU;
            Complex32::from_polar(0.3, phase)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random(state: &mut u32) -> f32 {
        *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*state >> 8) as f32 / (1 << 24) as f32
    }

    fn add_noise(x: &mut [Complex32], sigma: f32, seed: &mut u32) {
        for z in x {
            let r = sigma * (-2.0 * (1.0 - random(seed)).ln()).sqrt();
            *z += Complex32::from_polar(r, TAU * random(seed));
        }
    }

    #[test]
    fn reads_messages_at_common_rates() {
        for rate in [2_083_334.0, 2_400_000.0, 3_200_000.0] {
            let mut seed = 9;
            let mut x = vec![Complex32::default(); 1_000];
            let mut sent = Vec::new();
            for k in 0..20u8 {
                let len = if k % 2 == 0 { 34 } else { 18 };
                let mut m: Vec<u8> = (0..len).map(|i| i as u8 * 7 + k).collect();
                m[0] = if len == 34 { 1 << 3 } else { 0 };
                x.extend(modulate(&m, rate, f32::from(k) * 1_000.0 - 10_000.0));
                x.resize(x.len() + 700 + usize::from(k), Complex32::default());
                sent.push(m);
            }
            x.resize(x.len() + 2_000, Complex32::default());
            // 12 dB más fuerte que el ruido de toda la banda.
            add_noise(&mut x, 0.3 / 4.0 / 2f32.sqrt(), &mut seed);
            let mut u = Uat::new(rate);
            let mut got = Vec::new();
            x.chunks(4_096).for_each(|c| u.process(c, &mut got));
            let got: Vec<_> = got.into_iter().map(|f| f.bytes).collect();
            assert_eq!(got, sent, "{rate}");
        }
    }

    #[test]
    fn noise_invents_nothing() {
        let mut seed = 3;
        let mut x = vec![Complex32::default(); 2_400_000];
        add_noise(&mut x, 0.2, &mut seed);
        let mut got = Vec::new();
        Uat::new(2_400_000.0).process(&x, &mut got);
        assert_eq!(got, []);
    }
}
