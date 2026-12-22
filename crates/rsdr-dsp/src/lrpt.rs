//! LRPT: las imágenes de los satélites meteorológicos rusos Meteor-M, en 137 MHz.
//!
//! Señal: 72.000 símbolos OQPSK por segundo (I y Q se turnan, medio símbolo cada uno) con pulsos de
//! raíz de coseno alzado de 0,6 y codificación diferencial en cada rama. Adentro, el código
//! convolucional de largo 7 y bloques de 1024 bytes: marca de sincronismo, datos mezclados con una
//! secuencia fija y cuatro Reed-Solomon (255, 223) entrelazados.

use crate::rs;
use crate::viterbi;
use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::f32::consts::TAU;
use std::sync::Arc;

const SYMBOLS: f64 = 72_000.0;
/// Datos de cada bloque, sin el control.
pub const FRAME: usize = 892;
/// Bytes de un bloque, con la marca, y cuántos bits blandos son.
const BLOCK: usize = 1024;
const SOFT: usize = BLOCK * 16;
/// Lo que se decodifica de más, para que el final del bloque sea confiable.
const TAIL: usize = 160;
/// La marca 1ACFFC1D ya codificada.
const SYNC: u64 = 0x035D_49C2_4FF2_686B;
const POLYS: [u32; 2] = [0x4F, 0x6D];
/// Parecido con la marca para aceptarla: donde se la espera, y en cualquier lado.
const EXPECTED: f32 = 0.35;
const ANYWHERE: f32 = 0.6;
/// Bloques malos seguidos para volver a buscar la señal.
const LOST: u32 = 6;

/// Pulso: símbolos a cada lado y pasos por muestra.
const SPAN: f64 = 6.0;
const PHASES: usize = 32;
const ROLLOFF: f64 = 0.6;
/// Muestras con las que se mide la frecuencia, y cuánto se puede errar (Hz).
const POINTS: usize = 16_384;
const REACH: f64 = 9_000.0;

pub struct Lrpt {
    rate: f64,
    buf: Vec<Complex32>,
    /// Lugar en `buf` del próximo símbolo I.
    pos: f64,
    /// Muestras por símbolo, según se la viene midiendo.
    period: f64,
    taps: Vec<f32>,
    half: usize,
    level: f32,
    /// Portadora: la gruesa se resta antes del filtro y la fina la sigue el lazo (radianes por
    /// muestra y por símbolo).
    coarse: f64,
    turn: f64,
    phase: f32,
    freq: f32,
    last: [Complex32; 2],
    fft: Arc<dyn Fft<f32>>,
    probe: Vec<Complex32>,
    /// Bits blandos, y los dos anteriores para la codificación diferencial.
    soft: Vec<f32>,
    before: [f32; 2],
    synced: bool,
    bad: u32,
    locked: bool,
}

impl Lrpt {
    /// `rate`: de unas 160.000 a 300.000 muestras por segundo.
    pub fn new(rate: f64) -> Self {
        let sps = rate / SYMBOLS;
        let half = (SPAN * sps).ceil() as usize;
        let taps = (0..=2 * half * PHASES)
            .map(|i| {
                let t = (i as f64 / PHASES as f64 - half as f64) / sps;
                (pulse(t) / sps) as f32
            })
            .collect();
        Self {
            rate,
            buf: Vec::new(),
            pos: half as f64 + 1.0,
            period: sps,
            taps,
            half,
            level: 0.0,
            coarse: 0.0,
            turn: 0.0,
            phase: 0.0,
            freq: 0.0,
            last: Default::default(),
            fft: FftPlanner::new().plan_fft_forward(POINTS),
            probe: Vec::new(),
            soft: Vec::new(),
            before: [0.0; 2],
            synced: false,
            bad: 0,
            locked: false,
        }
    }

    /// Si se está recibiendo bien.
    pub fn locked(&self) -> bool {
        self.locked
    }

    /// Agrega a `frames` los bloques que llegaron enteros.
    pub fn process(&mut self, iq: &[Complex32], frames: &mut Vec<[u8; FRAME]>) {
        for &x in iq {
            if !self.locked {
                self.probe.push(x);
                if self.probe.len() == POINTS {
                    if let Some(f) = self.find_carrier() {
                        self.coarse = std::f64::consts::TAU * f / self.rate;
                        self.freq = 0.0;
                        self.period = self.rate / SYMBOLS;
                    }
                    self.probe.clear();
                }
            }
            self.turn = (self.turn + self.coarse) % std::f64::consts::TAU;
            self.buf
                .push(x * Complex32::from_polar(1.0, -self.turn as f32));
        }
        while self.pos + self.period + self.half as f64 + 2.0 < self.buf.len() as f64 {
            self.symbol();
        }
        let used = (self.pos as usize).saturating_sub(self.half + 1);
        self.buf.drain(..used);
        self.pos -= used as f64;
        while self.soft.len() >= SOFT + TAIL {
            self.block(frames);
        }
    }

    /// La señal al cuadrado tiene dos rayas, a la velocidad de los símbolos a cada lado del doble de
    /// la portadora.
    fn find_carrier(&self) -> Option<f64> {
        let mut x: Vec<Complex32> = self
            .probe
            .iter()
            .enumerate()
            .map(|(i, z)| z * z * (1.0 - (TAU * i as f32 / POINTS as f32).cos()))
            .collect();
        self.fft.process(&mut x);
        let bin = self.rate / POINTS as f64;
        let at = |hz: f64| x[((hz / bin).round() as i64).rem_euclid(POINTS as i64) as usize].norm();
        let reach = (2.0 * REACH / bin) as i64;
        let pairs: Vec<f32> = (-reach..=reach)
            .map(|k| at(k as f64 * bin + SYMBOLS) * at(k as f64 * bin - SYMBOLS))
            .collect();
        let (best, &top) = pairs.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
        let mean = pairs.iter().sum::<f32>() / pairs.len() as f32;
        (top > 40.0 * mean).then_some((best as i64 - reach) as f64 * bin / 2.0)
    }

    /// Salida del filtro en un momento cualquiera.
    fn at(&self, t: f64) -> Complex32 {
        let first = t.ceil() as usize - self.half;
        let shift = ((first as f64 + self.half as f64 - t) * PHASES as f64) as usize;
        self.buf[first..first + 2 * self.half]
            .iter()
            .zip(self.taps[shift..].iter().step_by(PHASES))
            .map(|(x, h)| x * h)
            .sum()
    }

    fn symbol(&mut self) {
        let (a, b) = (self.at(self.pos), self.at(self.pos + self.period / 2.0));
        let power = (a.norm_sqr() + b.norm_sqr()) / 2.0;
        self.level += (power - self.level) * if self.level == 0.0 { 1.0 } else { 0.002 };
        // I y Q valen 1 cada uno, y la otra rama está a mitad de camino: en promedio 1,5.
        let gain = (1.5 / (self.level + 1e-20)).sqrt();
        let first = a * Complex32::from_polar(gain, -self.phase);
        let second = b * Complex32::from_polar(gain, -self.phase - self.freq / 2.0);

        // Portadora: lo que cada rama deja ver en la otra.
        let error = (first.re.tanh() * first.im - second.im.tanh() * second.re) / 2.0;
        let error = error.clamp(-1.0, 1.0);
        let (kp, ki) = if self.locked {
            (0.008, 0.000_03)
        } else {
            (0.02, 0.000_2)
        };
        self.freq = (self.freq + ki * error).clamp(-0.2, 0.2);
        self.phase = (self.phase + self.freq + kp * error) % TAU;

        // Reloj: la rama que está cambiando tiene que pasar por cero justo en el medio.
        let [i, q] = self.last;
        let late = q.re * (first.re - i.re) + first.im * (second.im - q.im);
        let late = f64::from(late.clamp(-2.0, 2.0));
        let normal = self.rate / SYMBOLS;
        self.period =
            (self.period - 0.000_002 * late * normal).clamp(normal * 0.999, normal * 1.001);
        self.pos += self.period - 0.004 * late * normal;
        self.last = [first, second];

        for x in [first.re, second.im] {
            let v = x * self.before[0];
            self.soft
                .push((v.abs().sqrt() * v.signum()).clamp(-2.0, 2.0));
            self.before = [self.before[1], x];
        }
    }

    /// Parecido con la marca en ese lugar, y el signo de cada rama.
    fn sync_at(&self, at: usize) -> (f32, [f32; 2]) {
        let (mut sum, mut total) = ([0.0f32; 2], 0.0);
        for (i, x) in self.soft[at..at + 64].iter().enumerate() {
            sum[i % 2] += if SYNC >> (63 - i) & 1 == 1 { *x } else { -x };
            total += x.abs();
        }
        let score = (sum[0].abs() + sum[1].abs()) / (total + 1e-9);
        (score, sum.map(f32::signum))
    }

    fn block(&mut self, frames: &mut Vec<[u8; FRAME]>) {
        let mut at = 0;
        let (mut score, mut signs) = self.sync_at(0);
        if !self.synced || score < EXPECTED {
            for i in 0..SOFT {
                let (s, g) = self.sync_at(i);
                if s > score {
                    (at, score, signs) = (i, s, g);
                }
            }
            if score < ANYWHERE {
                self.soft.drain(..SOFT);
                self.failed();
                return;
            }
        }
        if at > 0 {
            // Entero recién cuando llegue el resto.
            self.soft.drain(..at);
            self.synced = true;
            return;
        }
        let soft: Vec<f32> = self.soft[..SOFT + TAIL]
            .iter()
            .enumerate()
            .map(|(i, x)| x * signs[i % 2])
            .collect();
        self.soft.drain(..SOFT);
        match decode(&soft) {
            Some(frame) => {
                frames.push(frame);
                self.synced = true;
                self.locked = true;
                self.bad = 0;
            }
            None => self.failed(),
        }
    }

    fn failed(&mut self) {
        self.bad += 1;
        if self.bad >= LOST {
            self.bad = 0;
            self.locked = false;
            self.synced = false;
            self.probe.clear();
        }
    }
}

/// Raíz de coseno alzado, con `t` en símbolos.
fn pulse(t: f64) -> f64 {
    use std::f64::consts::PI;
    let b = ROLLOFF;
    if t.abs() < 1e-9 {
        return 1.0 - b + 4.0 * b / PI;
    }
    let edge = 1.0 - (4.0 * b * t).powi(2);
    if edge.abs() < 1e-9 {
        let a = PI / (4.0 * b);
        return b / 2f64.sqrt() * ((1.0 + 2.0 / PI) * a.sin() + (1.0 - 2.0 / PI) * a.cos());
    }
    ((PI * t * (1.0 - b)).sin() + 4.0 * b * t * (PI * t * (1.0 + b)).cos()) / (PI * t * edge)
}

/// La secuencia que se le suma a los datos: x⁸ + x⁷ + x⁵ + x³ + 1, desde todos unos.
fn noise() -> impl Iterator<Item = u8> {
    let mut state = 0xFFu8;
    std::iter::repeat_with(move || {
        (0..8).fold(0, |byte, _| {
            let bit = state & 1;
            let new = (state >> 7 ^ state >> 5 ^ state >> 3 ^ state) & 1;
            state = state >> 1 | new << 7;
            byte << 1 | bit
        })
    })
}

/// Bits blandos de un bloque a sus datos, si se pudieron corregir.
fn decode(soft: &[f32]) -> Option<[u8; FRAME]> {
    let bits = viterbi::soft(soft, 7, &POLYS);
    let mut bytes = bits[..BLOCK * 8]
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| c.iter().fold(0, |v, &b| v << 1 | u8::from(b)))
        .skip(4)
        .zip(noise())
        .map(|(x, n)| x ^ n)
        .collect::<Vec<u8>>();
    for i in 0..4 {
        let mut word: [u8; rs::N] = std::array::from_fn(|j| bytes[4 * j + i]);
        rs::CCSDS.correct(&mut word, 32, 0)?;
        for (j, x) in word.into_iter().enumerate() {
            bytes[4 * j + i] = x;
        }
    }
    // Todo ceros también es una palabra válida.
    (bytes[0] != 0).then(|| std::array::from_fn(|i| bytes[i]))
}

/// Señal de prueba: los bloques, a `rate` muestras por segundo.
pub fn modulate(frames: &[[u8; FRAME]], rate: f64) -> Vec<Complex32> {
    let mut bits = Vec::new();
    for f in frames {
        let mut bytes = f.to_vec();
        bytes.resize(BLOCK - 4, 0);
        for i in 0..4 {
            let mut word: [u8; rs::N] = std::array::from_fn(|j| bytes[4 * j + i]);
            rs::CCSDS.encode(&mut word, 32);
            for (j, x) in word.into_iter().enumerate() {
                bytes[4 * j + i] = x;
            }
        }
        let mixed = bytes.iter().zip(noise()).map(|(x, n)| x ^ n);
        for b in [0x1A, 0xCF, 0xFC, 0x1D].into_iter().chain(mixed) {
            bits.extend((0..8).rev().map(|i| b >> i & 1 == 1));
        }
    }
    // Código convolucional y después el diferencial de cada rama.
    let (mut state, mut rails) = (0u32, [1.0f64; 2]);
    let mut halves = Vec::new();
    for b in bits {
        state = (state << 1 | u32::from(b)) & 0x7F;
        for (r, p) in rails.iter_mut().zip(POLYS) {
            if (state & p).count_ones() % 2 == 0 {
                *r = -*r;
            }
            halves.push(*r);
        }
    }
    let sps = rate / SYMBOLS;
    let n = (halves.len() as f64 / 2.0 * sps) as usize;
    (0..n)
        .map(|i| {
            let t = i as f64 / sps;
            let mut sum = [0.0; 2];
            for k in (t - SPAN).ceil().max(0.0) as usize..=(t + SPAN) as usize {
                for (r, s) in sum.iter_mut().enumerate() {
                    if let Some(h) = halves.get(2 * k + r) {
                        *s += h * pulse(t - k as f64 - r as f64 / 2.0);
                    }
                }
            }
            Complex32::new(sum[0] as f32, sum[1] as f32)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(n: usize) -> Vec<[u8; FRAME]> {
        let mut x = 7u32;
        (0..n)
            .map(|_| {
                std::array::from_fn(|i| {
                    x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    if i == 0 { 0x40 } else { (x >> 16) as u8 }
                })
            })
            .collect()
    }

    fn channel(signal: &mut [Complex32], rate: f64, offset: f64, sigma: f32) {
        let mut x = 3u32;
        let mut random = move || {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 8) as f32 / (1 << 24) as f32 + 1e-9
        };
        for (i, z) in signal.iter_mut().enumerate() {
            let turn = (offset * i as f64 / rate).fract() as f32;
            let (a, b) = (random(), random());
            let n = Complex32::from_polar(sigma * (-2.0 * a.ln()).sqrt(), TAU * b);
            *z = *z * Complex32::from_polar(1.0, TAU * turn + 0.6) + n;
        }
    }

    #[test]
    fn receives_mistuned_and_noisy() {
        let sent = frames(16);
        for (rate, offset, sigma) in [
            (200_000.0, 0.0, 0.0),
            (187_500.0, 3_700.0, 0.6),
            (240_000.0, -6_100.0, 0.6),
        ] {
            let mut signal = modulate(&sent, rate);
            channel(&mut signal, rate, offset, sigma);
            let mut got = Vec::new();
            let mut lrpt = Lrpt::new(rate);
            for c in signal.chunks(5_003) {
                lrpt.process(c, &mut got);
            }
            // Al principio busca la señal, y el último necesita lo que sigue.
            assert!(got.len() >= 11, "{rate} {offset}: {}", got.len());
            let first = sent.iter().position(|f| *f == got[0]).unwrap();
            assert_eq!(got, sent[first..first + got.len()]);
        }
    }

    /// `LRPT=grabación.fc32 LRPT_RATE=144000 cargo test ... -- --ignored lrpt`
    #[test]
    #[ignore]
    fn recording() {
        let raw = std::fs::read(std::env::var("LRPT").unwrap()).unwrap();
        let rate: f64 = std::env::var("LRPT_RATE").unwrap().parse().unwrap();
        let f = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
        let iq: Vec<Complex32> = raw
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| Complex32::new(f(&b[..4]), f(&b[4..])))
            .collect();
        // El doble de muestras: a dos por símbolo las rayas de la portadora se pisan.
        let taps = crate::fir::lowpass(63, 0.25);
        let mut fast = vec![Complex32::default(); 2 * iq.len()];
        for (z, x) in fast.iter_mut().step_by(2).zip(&iq) {
            *z = x * 2.0;
        }
        let fast: Vec<Complex32> = fast
            .windows(taps.len())
            .map(|w| w.iter().zip(&taps).map(|(x, h)| x * h).sum())
            .collect();
        let mut lrpt = Lrpt::new(2.0 * rate);
        let mut all = Vec::new();
        for (i, c) in fast.chunks(2 * rate as usize).enumerate() {
            let before = all.len();
            lrpt.process(c, &mut all);
            println!(
                "{i} s: {} bloques, corrimiento {:.0} Hz, {}",
                all.len() - before,
                lrpt.coarse * lrpt.rate / std::f64::consts::TAU
                    + f64::from(lrpt.freq) * SYMBOLS / std::f64::consts::TAU,
                lrpt.locked
            );
        }
        if let Ok(out) = std::env::var("LRPT_OUT") {
            std::fs::write(out, all.concat()).unwrap();
        }
    }
}
