//! Filtros FIR: diseño por ventana (sinc con ventana Blackman) y decimadores.

use num_complex::Complex32;
use std::f32::consts::PI;

/// Cantidad de coeficientes (impar) para una banda de transición `transition`,
/// normalizada a la frecuencia de muestreo (0..0.5). Ventana Blackman: ~74 dB de rechazo.
pub fn taps_for_transition(transition: f32) -> usize {
    let n = (5.5 / transition.max(1e-4)).ceil() as usize;
    (n.max(5)) | 1
}

/// Pasabajos de fase lineal con ganancia 1 en continua.
/// `cutoff` normalizado a la frecuencia de muestreo (0..0.5).
pub fn lowpass(num_taps: usize, cutoff: f32) -> Vec<f32> {
    let n = num_taps | 1;
    let m = (n - 1) as f32;
    let mut h: Vec<f32> = (0..n)
        .map(|i| {
            let x = i as f32 - m / 2.0;
            let sinc = if x == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * PI * cutoff * x).sin() / (PI * x)
            };
            let w = 0.42 - 0.5 * (2.0 * PI * i as f32 / m).cos()
                + 0.08 * (4.0 * PI * i as f32 / m).cos();
            sinc * w
        })
        .collect();
    let sum: f32 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= sum);
    h
}

/// Pasabanda complejo de `low` a `high` (Hz, pueden ser negativos) a la tasa `rate`.
pub fn complex_bandpass(rate: f32, low: f32, high: f32, transition_hz: f32) -> Vec<Complex32> {
    let (low, high) = if low <= high {
        (low, high)
    } else {
        (high, low)
    };
    let half = ((high - low) / 2.0).max(1.0);
    let center = (high + low) / 2.0;
    let n = taps_for_transition(transition_hz / rate);
    let lp = lowpass(n, half / rate);
    let mid = (n - 1) as f32 / 2.0;
    lp.iter()
        .enumerate()
        .map(|(i, &v)| Complex32::from_polar(v, 2.0 * PI * center / rate * (i as f32 - mid)))
        .collect()
}

/// Decimador FIR de una etapa para señales complejas (coeficientes reales).
pub struct FirDecimator {
    taps: Vec<f32>,
    decim: usize,
    buf: Vec<Complex32>,
    next: usize,
}

impl FirDecimator {
    pub fn new(taps: Vec<f32>, decim: usize) -> Self {
        let buf = vec![Complex32::default(); taps.len() - 1];
        Self {
            taps,
            decim: decim.max(1),
            buf,
            next: 0,
        }
    }

    pub fn process(&mut self, input: &[Complex32], out: &mut Vec<Complex32>) {
        self.buf.extend_from_slice(input);
        let n = self.taps.len();
        while self.next + n <= self.buf.len() {
            let w = &self.buf[self.next..self.next + n];
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (s, t) in w.iter().zip(&self.taps) {
                re += s.re * t;
                im += s.im * t;
            }
            out.push(Complex32::new(re, im));
            self.next += self.decim;
        }
        let consumed = self.next.min(self.buf.len());
        self.buf.drain(..consumed);
        self.next -= consumed;
    }
}

/// Filtro FIR complejo sin decimación (filtro de canal).
pub struct ComplexFir {
    taps: Vec<Complex32>,
    buf: Vec<Complex32>,
}

impl ComplexFir {
    pub fn new(taps: Vec<Complex32>) -> Self {
        let buf = vec![Complex32::default(); taps.len() - 1];
        // Se invierten para recorrer el buffer hacia adelante (convolución).
        let taps = taps.into_iter().rev().collect();
        Self { taps, buf }
    }

    /// Cambia los coeficientes sin perder la historia, para mover el filtro sin cortes.
    pub fn set_taps(&mut self, taps: Vec<Complex32>) {
        if taps.len() == self.taps.len() {
            self.taps = taps.into_iter().rev().collect();
        } else {
            *self = Self::new(taps);
        }
    }

    pub fn process_in_place(&mut self, data: &mut [Complex32]) {
        let n = self.taps.len();
        self.buf.extend_from_slice(data);
        for (i, d) in data.iter_mut().enumerate() {
            let w = &self.buf[i..i + n];
            let (mut re, mut im) = (0.0f32, 0.0f32);
            for (s, t) in w.iter().zip(&self.taps) {
                re += s.re * t.re - s.im * t.im;
                im += s.re * t.im + s.im * t.re;
            }
            *d = Complex32::new(re, im);
        }
        let keep = self.buf.len() - (n - 1);
        self.buf.drain(..keep);
    }
}

/// Decimación en varias etapas: mucho más barata que una sola etapa con un filtro enorme.
/// Cada etapa solo debe proteger la banda útil final (`protect_hz` a cada lado del centro).
pub struct Decimator {
    stages: Vec<FirDecimator>,
    scratch: Vec<Complex32>,
}

impl Decimator {
    pub fn new(in_rate: f64, total: usize, protect_hz: f64) -> Self {
        let mut stages = Vec::new();
        let mut rate = in_rate;
        for d in split_factors(total) {
            let out_rate = rate / d as f64;
            let edge = protect_hz.min(out_rate * 0.45);
            let transition = ((out_rate - 2.0 * edge) / rate).max(0.01) as f32;
            let cutoff = ((edge / rate) as f32 + transition / 2.0).min(0.49);
            stages.push(FirDecimator::new(
                lowpass(taps_for_transition(transition), cutoff),
                d,
            ));
            rate = out_rate;
        }
        Self {
            stages,
            scratch: Vec::new(),
        }
    }

    pub fn process(&mut self, input: &[Complex32], out: &mut Vec<Complex32>) {
        if self.stages.is_empty() {
            out.extend_from_slice(input);
            return;
        }
        let mut cur: Vec<Complex32> = input.to_vec();
        let last = self.stages.len() - 1;
        for (i, st) in self.stages.iter_mut().enumerate() {
            if i == last {
                st.process(&cur, out);
            } else {
                self.scratch.clear();
                st.process(&cur, &mut self.scratch);
                std::mem::swap(&mut cur, &mut self.scratch);
            }
        }
    }
}

/// El mayor divisor `d <= max` cuyos factores primos son todos <= 7, para decimar barato.
pub fn smooth_decimation(max: usize) -> usize {
    (1..=max.max(1))
        .rev()
        .find(|&d| largest_prime_factor(d) <= 7)
        .unwrap_or(1)
}

fn largest_prime_factor(mut n: usize) -> usize {
    let mut f = 2;
    let mut largest = 1;
    while n > 1 {
        if n.is_multiple_of(f) {
            largest = f;
            n /= f;
        } else {
            f += 1;
        }
    }
    largest
}

/// Reparte la decimación en etapas de hasta 10, de mayor a menor.
fn split_factors(total: usize) -> Vec<usize> {
    let mut primes = Vec::new();
    let (mut n, mut f) = (total.max(1), 2);
    while n > 1 {
        if n.is_multiple_of(f) {
            primes.push(f);
            n /= f;
        } else {
            f += 1;
        }
    }
    primes.sort_unstable_by(|a, b| b.cmp(a));
    let mut stages: Vec<usize> = Vec::new();
    for p in primes {
        match stages.iter_mut().find(|s| **s * p <= 10) {
            Some(s) => *s *= p,
            None => stages.push(p),
        }
    }
    stages.sort_unstable_by(|a, b| b.cmp(a));
    stages
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: f32, f: f32, n: usize) -> Vec<Complex32> {
        (0..n)
            .map(|i| Complex32::from_polar(1.0, 2.0 * PI * f / rate * i as f32))
            .collect()
    }

    fn rms(v: &[Complex32]) -> f32 {
        (v.iter().map(|c| c.norm_sqr()).sum::<f32>() / v.len() as f32).sqrt()
    }

    #[test]
    fn factors() {
        assert_eq!(split_factors(50), vec![10, 5]);
        assert_eq!(split_factors(200), vec![10, 10, 2]);
        assert_eq!(smooth_decimation(53), 50);
        assert_eq!(smooth_decimation(1), 1);
    }

    #[test]
    fn decimator_keeps_passband_and_rejects_aliases() {
        let rate = 2_400_000.0;
        let mut d = Decimator::new(rate as f64, 50, 10_000.0);
        let mut out = Vec::new();
        d.process(&tone(rate, 5_000.0, 240_000), &mut out);
        assert_eq!(out.len(), 240_000 / 50);
        assert!(
            (rms(&out[200..]) - 1.0).abs() < 0.02,
            "paso {}",
            rms(&out[200..])
        );

        // 300 kHz caería sobre la banda útil sin filtro; debe quedar muy atenuado.
        let mut out = Vec::new();
        d.process(&tone(rate, 300_000.0, 240_000), &mut out);
        assert!(rms(&out[200..]) < 0.001, "alias {}", rms(&out[200..]));
    }

    #[test]
    fn bandpass_selects_one_side() {
        let rate = 12_000.0;
        let mut f = ComplexFir::new(complex_bandpass(rate, 300.0, 2700.0, 300.0));
        let mut usb = tone(rate, 1500.0, 12_000);
        f.process_in_place(&mut usb);
        let mut f = ComplexFir::new(complex_bandpass(rate, 300.0, 2700.0, 300.0));
        let mut lsb = tone(rate, -1500.0, 12_000);
        f.process_in_place(&mut lsb);
        assert!((rms(&usb[500..]) - 1.0).abs() < 0.02);
        assert!(rms(&lsb[500..]) < 0.001);
    }
}
