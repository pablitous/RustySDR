//! Base de las señales digitales en FM, de 4 tonos (DMR, YSF) o de 2 (D-Star, POCSAG, FLEX): del IQ a los símbolos, y búsqueda de los sincronismos por correlación.

use rsdr_dsp::Complex32;
use rsdr_dsp::fir::{ComplexFir, complex_bandpass};
use std::collections::VecDeque;

/// Símbolos por segundo de las radios digitales.
pub const BAUD: f64 = 4800.0;

/// Símbolos (−3, −1, +1 o +3) de `count` pares de bits.
pub fn symbols(word: u64, count: usize) -> Vec<f32> {
    (0..count)
        .rev()
        .map(|i| [1.0, 3.0, -1.0, -3.0][(word >> (2 * i) & 3) as usize])
        .collect()
}

/// Símbolos (−1 o +1) de `count` bits.
pub fn two_level(word: u64, count: usize) -> Vec<f32> {
    (0..count)
        .rev()
        .map(|i| if word >> i & 1 == 1 { 1.0 } else { -1.0 })
        .collect()
}

/// Filtro gaussiano, cuyo ancho a −3 dB es `bt` veces los símbolos por segundo.
fn gaussian(sps: f64, bt: f64) -> Vec<f32> {
    let sigma = 2f64.ln().sqrt() / (std::f64::consts::TAU * bt) * sps;
    let half = (3.0 * sigma).ceil() as i64;
    let h: Vec<f64> = (-half..=half)
        .map(|n| (-(n as f64 / sigma).powi(2) / 2.0).exp())
        .collect();
    let sum: f64 = h.iter().sum();
    h.iter().map(|x| (x / sum) as f32).collect()
}

/// Filtro de raíz de coseno realzado, igual al del transmisor: 0,2 es lo común en `alpha`.
pub fn rrc(sps: f64, alpha: f64) -> Vec<f32> {
    use std::f64::consts::PI;
    let half = (4.0 * sps).round() as i64;
    let h: Vec<f64> = (-half..=half)
        .map(|n| {
            let t = n as f64 / sps;
            let d = 1.0 - (4.0 * alpha * t).powi(2);
            if n == 0 {
                1.0 - alpha + 4.0 * alpha / PI
            } else if d.abs() < 1e-6 {
                let x = PI / (4.0 * alpha);
                alpha / 2f64.sqrt() * ((1.0 + 2.0 / PI) * x.sin() + (1.0 - 2.0 / PI) * x.cos())
            } else {
                ((PI * t * (1.0 - alpha)).sin() + 4.0 * alpha * t * (PI * t * (1.0 + alpha)).cos())
                    / (PI * t * d)
            }
        })
        .collect();
    let sum: f64 = h.iter().sum();
    h.iter().map(|x| (x / sum) as f32).collect()
}

/// Un sincronismo encontrado: dónde empieza y cómo se leen los símbolos a su alrededor.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sync {
    pub at: f64,
    /// Cuál de los buscados, y si llegó con los símbolos cambiados de signo.
    pub pattern: usize,
    pub inverted: bool,
    /// Corrimiento y escala de la señal (Hz).
    pub center: f32,
    pub unit: f32,
    pub quality: f32,
}

/// Señal filtrada, con posiciones absolutas (en muestras).
pub struct Signal {
    /// Muestras por símbolo.
    pub sps: f64,
    taps: Vec<f32>,
    raw: Vec<f32>,
    y: Vec<f32>,
    /// Posición de `y[0]`.
    base: u64,
}

impl Signal {
    /// Para 4 tonos.
    pub fn new(rate: f64) -> Self {
        Self::shaped(rate, 0.2)
    }

    /// Para 4 tonos, con otro filtro.
    pub fn shaped(rate: f64, alpha: f64) -> Self {
        let sps = rate / BAUD;
        Self::with(sps, rrc(sps, alpha))
    }

    /// Para 4 tonos cuando el transmisor los manda sin aplanar el filtro (NXDN): el receptor
    /// además promedia lo que dura un símbolo.
    pub fn integrated(rate: f64, baud: f64) -> Self {
        let sps = rate / baud;
        let taps = rrc(sps, 0.2);
        let width = sps.round() as usize;
        let sum = |i: usize| -> f32 {
            let first = (i + 1).saturating_sub(width);
            taps[first..taps.len().min(i + 1)].iter().sum()
        };
        let both = (0..taps.len() + width - 1).map(|i| sum(i) / width as f32);
        Self::with(sps, both.collect())
    }

    /// Para dos tonos, que no tiene un filtro del receptor establecido: este es el que mejor
    /// anduvo con D-Star.
    pub fn two_level(rate: f64, baud: f64) -> Self {
        let sps = rate / baud;
        Self::with(sps, gaussian(sps, 0.5))
    }

    fn with(sps: f64, taps: Vec<f32>) -> Self {
        Self {
            sps,
            raw: vec![0.0; taps.len() - 1],
            taps,
            y: Vec::new(),
            base: 0,
        }
    }

    /// Cuánto atrasa el filtro (muestras).
    pub fn delay(&self) -> f64 {
        (self.taps.len() - 1) as f64 / 2.0
    }

    pub fn push(&mut self, hz: &[f32]) {
        self.raw.extend_from_slice(hz);
        let n = self.taps.len();
        self.y.extend(
            self.raw
                .windows(n)
                .map(|w| w.iter().zip(&self.taps).map(|(a, b)| a * b).sum::<f32>()),
        );
        self.raw.drain(..self.raw.len() + 1 - n);
    }

    pub fn end(&self) -> f64 {
        self.base as f64 + self.y.len() as f64
    }

    pub fn drop_before(&mut self, at: f64) {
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
    fn compare(&self, at: f64, patterns: &[Vec<f32>]) -> Sync {
        let mut best = Sync {
            at,
            ..Default::default()
        };
        for (pattern, p) in patterns.iter().enumerate() {
            let n = p.len() as f32;
            let v: Vec<f32> = (0..p.len())
                .map(|k| self.value(at + k as f64 * self.sps))
                .collect();
            let mean = v.iter().sum::<f32>() / n;
            let power: f32 = v.iter().map(|x| (x - mean) * (x - mean)).sum();
            let pm = p.iter().sum::<f32>() / n;
            let pp: f32 = p.iter().map(|p| (p - pm) * (p - pm)).sum();
            let cov: f32 = v.iter().zip(p).map(|(x, p)| (x - mean) * (p - pm)).sum();
            let quality = cov.abs() / (power * pp).sqrt().max(1e-9);
            if quality > best.quality {
                let slope = cov / pp;
                best = Sync {
                    at,
                    pattern,
                    inverted: cov < 0.0,
                    center: mean - slope * pm,
                    unit: slope.abs(),
                    quality,
                };
            }
        }
        best
    }

    /// `count` símbolos (dos bits cada uno) desde `from`, contando desde el sincronismo en `at`.
    pub fn bits(&self, s: &Sync, at: f64, from: i32, count: usize) -> Vec<bool> {
        (0..count)
            .flat_map(|k| {
                let t = at + (from as f64 + k as f64) * self.sps;
                let v = (self.value(t) - s.center) / s.unit;
                [v < 0.0, v.abs() > 2.0]
            })
            .collect()
    }

    /// Lo mismo para dos tonos: un bit por símbolo.
    pub fn binary(&self, s: &Sync, at: f64, from: i32, count: usize) -> Vec<bool> {
        (0..count)
            .map(|k| {
                let t = at + (from as f64 + k as f64) * self.sps;
                (self.value(t) > s.center) != s.inverted
            })
            .collect()
    }

    /// `count` símbolos desde `at`, en unidades del sincronismo y siguiendo el reloj del
    /// transmisor, para tramas largas.
    pub fn track(&self, s: &Sync, at: f64, count: usize) -> Vec<f32> {
        let unit = if s.inverted { -s.unit } else { s.unit };
        let read = |t: f64| (self.value(t) - s.center) / unit;
        let mut out: Vec<f32> = Vec::with_capacity(count);
        let mut t = at;
        for _ in 0..count {
            let v = read(t);
            if let Some(&last) = out.last()
                && (last > 0.0) != (v > 0.0)
            {
                // Entre dos símbolos opuestos, a mitad de camino la señal pasa por el promedio.
                let expected = (last + v) / 2.0;
                let late = (read(t - self.sps / 2.0) - expected) * v.signum();
                t -= f64::from(late.clamp(-1.0, 1.0)) * 0.02 * self.sps;
            }
            out.push(v);
            t += self.sps;
        }
        out
    }
}

/// Buscador de sincronismos.
pub struct Finder {
    patterns: Vec<Vec<f32>>,
    len: usize,
    /// Desviación normal (Hz) de cada unidad.
    unit: f32,
    /// Parecido mínimo (1 = idéntico).
    min_match: f32,
    /// Hasta dónde se buscó.
    pub scan: f64,
    candidate: Option<Sync>,
    pub found: VecDeque<Sync>,
}

impl Finder {
    /// Todos los `patterns` tienen que ser igual de largos.
    pub fn new(patterns: Vec<Vec<f32>>, unit: f32, min_match: f32) -> Self {
        Self {
            len: patterns[0].len(),
            patterns,
            unit,
            min_match,
            scan: 0.0,
            candidate: None,
            found: VecDeque::new(),
        }
    }

    /// Busca en lo que llegó, y se queda con el máximo de cada uno.
    pub fn search(&mut self, signal: &Signal) {
        let sps = signal.sps;
        // Alcanza con mirar unas cinco veces por símbolo, y afinar después.
        let step = (sps / 5.0).floor().max(1.0);
        let last = signal.end() - (self.len as f64 + 1.0) * sps;
        while self.scan < last {
            let s = signal.compare(self.scan, &self.patterns);
            if s.quality > self.min_match && self.candidate.is_none_or(|c| s.quality > c.quality) {
                self.candidate = Some(s);
            }
            if let Some(c) = self.candidate
                && self.scan - c.at > 1.5 * sps
            {
                self.candidate = None;
                let c = [-0.6, -0.4, -0.2, 0.2, 0.4, 0.6]
                    .iter()
                    .map(|d| signal.compare(c.at + d * step, &self.patterns))
                    .fold(c, |a, b| if b.quality > a.quality { b } else { a });
                if (self.unit * 0.5..self.unit * 1.5).contains(&c.unit) && c.center.abs() < 2_500.0
                {
                    self.found.push_back(c);
                }
            }
            self.scan += step;
        }
    }
}

impl Finder {
    /// Dónde empieza la próxima trama: donde se espera (`step` después de la última, que viene con
    /// las que llevan sin sincronismo), o donde apareció uno. `near`: cuánto puede correrse.
    pub fn next_frame(&mut self, track: Option<(Sync, u32)>, step: f64, near: f64) -> Option<Sync> {
        let Some((last, misses)) = track else {
            return self.found.pop_front();
        };
        let expected = last.at + step;
        while let Some(&s) = self.found.front() {
            if s.at > expected + near {
                break;
            }
            self.found.pop_front();
            // Antes de lo esperado solo vale si ya venía mal: si no, es voz que se le parece.
            if s.at > expected - near || misses > 0 {
                return Some(s);
            }
        }
        // Todavía puede estar por aparecer.
        if self.scan < expected + 2.0 * near {
            return None;
        }
        Some(Sync {
            at: expected,
            quality: 0.0,
            ..last
        })
    }
}

/// IQ del canal ya centrado → frecuencia instantánea (Hz).
pub struct Discriminator {
    filter: ComplexFir,
    prev: Complex32,
    scale: f32,
}

impl Discriminator {
    /// `width`: cuánto deja pasar a cada lado del centro (Hz).
    pub fn new(rate: f64, width: f32) -> Self {
        Self {
            filter: ComplexFir::new(complex_bandpass(rate as f32, -width, width, 2_500.0)),
            prev: Complex32::new(1.0, 0.0),
            scale: (rate / std::f64::consts::TAU) as f32,
        }
    }

    pub fn process(&mut self, iq: &mut [Complex32], out: &mut Vec<f32>) {
        self.filter.process_in_place(iq);
        out.clear();
        for &x in iq.iter() {
            out.push((x * self.prev.conj()).arg() * self.scale);
            self.prev = x;
        }
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;

    pub const RATE: f64 = 48_000.0;

    pub fn noise(count: usize, sigma: f32) -> Vec<f32> {
        let mut next = super::super::text::testing::noise(sigma);
        (0..count).map(|_| next()).collect()
    }

    pub fn to_symbols(bits: &[bool]) -> Vec<f32> {
        bits.chunks(2)
            .map(|b| if b[1] { 3.0 } else { 1.0 } * if b[0] { -1.0 } else { 1.0 })
            .collect()
    }

    /// Símbolos → frecuencia, con el filtro del transmisor.
    pub fn modulate(syms: &[f32], unit: f32, center: f32, noise_hz: f32) -> Vec<f32> {
        modulate_with(syms, unit, center, noise_hz, 0.2)
    }

    pub fn modulate_with(
        syms: &[f32],
        unit: f32,
        center: f32,
        noise_hz: f32,
        alpha: f64,
    ) -> Vec<f32> {
        let sps = (RATE / BAUD) as usize;
        let taps = rrc(sps as f64, alpha);
        let mut x = vec![0.0f32; syms.len() * sps + taps.len()];
        for (i, s) in syms.iter().enumerate() {
            for (k, t) in taps.iter().enumerate() {
                x[i * sps + k] += s * unit * t * sps as f32;
            }
        }
        let n = noise(x.len(), noise_hz);
        x.iter().zip(n).map(|(a, b)| a + b + center).collect()
    }

    /// Bits → frecuencia en GMSK (BT = 0,5, desviación de 1200 Hz).
    pub fn gmsk(bits: &[bool], center: f32, noise_hz: f32) -> Vec<f32> {
        let sps = (RATE / BAUD) as usize;
        let taps = gaussian(sps as f64, 0.5);
        let mut x = vec![0.0f32; bits.len() * sps + taps.len()];
        for (i, &b) in bits.iter().enumerate() {
            for n in i * sps..(i + 1) * sps {
                for (k, t) in taps.iter().enumerate() {
                    x[n + k] += if b { 1_200.0 * t } else { -1_200.0 * t };
                }
            }
        }
        let n = noise(x.len(), noise_hz);
        x.iter().zip(n).map(|(a, b)| a + b + center).collect()
    }

    /// Frecuencia de una grabación a 48 kHz: IQ de 16 bits (`.wav`), o ya demodulada (`.dis`).
    pub fn recording(path: &str, scale: f32) -> Vec<f32> {
        let v: Vec<f32> = std::fs::read(path)
            .unwrap()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32)
            .collect();
        if !path.ends_with(".wav") {
            return v.iter().map(|x| x * scale).collect();
        }
        // La única que hay tiene I y Q cambiados.
        let mut iq: Vec<Complex32> = v[22..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| Complex32::new(c[1], c[0]))
            .collect();
        let mut hz = Vec::new();
        Discriminator::new(RATE, 6_000.0).process(&mut iq, &mut hz);
        hz
    }
}
