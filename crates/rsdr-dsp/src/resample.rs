//! Remuestreo fraccionario de audio (señal real) con sinc enventanado y tabla interpolada.

use num_complex::Complex32;
use std::f32::consts::PI;

const PHASES: usize = 64;

pub struct Resampler {
    /// Muestras de entrada por muestra de salida.
    step: f64,
    half: usize,
    /// Respuesta tabulada: `table[k * PHASES + p]`.
    table: Vec<f32>,
    buf: Vec<f32>,
    /// Posición (en muestras de `buf`) de la próxima salida.
    pos: f64,
}

impl Resampler {
    /// `cutoff_hz`: frecuencia de corte del pasabajos (se limita a 0.45 de la menor de las dos tasas).
    pub fn new(in_rate: f64, out_rate: f64, cutoff_hz: f64) -> Self {
        let step = in_rate / out_rate;
        let cutoff = cutoff_hz.min(0.45 * in_rate.min(out_rate)) / in_rate; // normalizado a la entrada
        // Ancho de transición ~ 10 % de la tasa menor.
        let transition = 0.1 * in_rate.min(out_rate) / in_rate;
        let half = ((5.5 / transition) / 2.0).ceil().clamp(4.0, 512.0) as usize;
        let len = 2 * half;
        let mut table = vec![0.0f32; (len + 1) * PHASES];
        for k in 0..=len {
            for p in 0..PHASES {
                let x = k as f64 - half as f64 + p as f64 / PHASES as f64;
                table[k * PHASES + p] = kernel(x as f32, cutoff as f32, half as f32);
            }
        }
        let buf = vec![0.0; len];
        Self {
            step,
            half,
            table,
            buf,
            pos: half as f64,
        }
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.buf.extend_from_slice(input);
        let len = 2 * self.half;
        while (self.pos.floor() as usize) + self.half < self.buf.len() {
            let base = self.pos.floor() as usize;
            let frac = self.pos - base as f64;
            let fp = frac * PHASES as f64;
            let p0 = fp.floor() as usize;
            let a = (fp - p0 as f64) as f32;
            let start = base + 1 - self.half;
            let mut acc = 0.0f32;
            for k in 0..len {
                // Distancia de la muestra `start+k` a la salida: (k - half + 1) - frac.
                // Usamos la tabla en sentido inverso: índice (len - 1 - k) con fase `frac`.
                let idx = (len - 1 - k) * PHASES + p0;
                let h = self.table[idx] * (1.0 - a) + self.table[idx + 1] * a;
                acc += self.buf[start + k] * h;
            }
            out.push(acc);
            self.pos += self.step;
        }
        let drop = (self.pos.floor() as usize).saturating_sub(self.half);
        if drop > 0 {
            self.buf.drain(..drop);
            self.pos -= drop as f64;
        }
    }
}

/// Remuestreo de banda ancha para IQ: pasa de una tasa cualquiera a otra conservando el 90 % central.
/// Es para los equipos que no tienen la tasa pedida.
pub struct IqResampler {
    /// Avance por salida en la entrada: `num / den` muestras.
    num: u64,
    den: u64,
    taps: usize,
    phases: usize,
    /// Un filtro por fase, uno detrás de otro.
    table: Vec<f32>,
    buf: Vec<Complex32>,
    pos: usize,
    frac: u64,
}

impl IqResampler {
    pub fn new(in_rate: u64, out_rate: u64) -> Self {
        let (in_rate, out_rate) = (in_rate.max(1), out_rate.max(1));
        let gcd = {
            let (mut a, mut b) = (in_rate, out_rate);
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a
        };
        let (num, den) = (in_rate / gcd, out_rate / gcd);
        // Entre tasas redondas hay pocas fases y son exactas; si no, se usa la más cercana.
        let phases = den.min(1024) as usize;
        let small = in_rate.min(out_rate) as f64 / in_rate as f64;
        let taps = (5.5 / (0.1 * small)).ceil() as usize;
        let half = taps as f64 / 2.0;
        let mut table = Vec::with_capacity(taps * phases);
        for p in 0..phases {
            let shift = p as f64 / phases as f64;
            let at = table.len();
            table.extend((0..taps).map(|k| {
                kernel(
                    (k as f64 - half - shift) as f32,
                    (0.5 * small) as f32,
                    half as f32 + 1.0,
                )
            }));
            let sum: f32 = table[at..].iter().sum();
            table[at..].iter_mut().for_each(|v| *v /= sum);
        }
        Self {
            num,
            den,
            taps,
            phases,
            table,
            buf: vec![Complex32::default(); taps - 1],
            pos: 0,
            frac: 0,
        }
    }

    pub fn process(&mut self, input: &[Complex32], out: &mut Vec<Complex32>) {
        self.buf.extend_from_slice(input);
        while self.pos + self.taps <= self.buf.len() {
            let p = (self.frac as u128 * self.phases as u128 / self.den as u128) as usize;
            let taps = &self.table[p * self.taps..(p + 1) * self.taps];
            let w = &self.buf[self.pos..self.pos + self.taps];
            // En grupos de 4 para que el compilador use instrucciones vectoriales.
            let mut acc = [0.0f32; 8];
            let (wc, wr) = w.as_chunks::<4>();
            let (tc, tr) = taps.as_chunks::<4>();
            for (s, t) in wc.iter().zip(tc) {
                for i in 0..4 {
                    acc[2 * i] += s[i].re * t[i];
                    acc[2 * i + 1] += s[i].im * t[i];
                }
            }
            let mut z = Complex32::new(
                acc[0] + acc[2] + acc[4] + acc[6],
                acc[1] + acc[3] + acc[5] + acc[7],
            );
            for (s, t) in wr.iter().zip(tr) {
                z += s * t;
            }
            out.push(z);
            self.frac += self.num;
            self.pos += (self.frac / self.den) as usize;
            self.frac %= self.den;
        }
        let used = self.pos.min(self.buf.len());
        self.buf.drain(..used);
        self.pos -= used;
    }
}

fn kernel(x: f32, cutoff: f32, half: f32) -> f32 {
    if x.abs() >= half {
        return 0.0;
    }
    let sinc = if x == 0.0 {
        2.0 * cutoff
    } else {
        (2.0 * PI * cutoff * x).sin() / (PI * x)
    };
    let t = (x / half + 1.0) / 2.0; // 0..1
    let w = 0.42 - 0.5 * (2.0 * PI * t).cos() + 0.08 * (4.0 * PI * t).cos();
    sinc * w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: f64, f: f64, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * f / rate * i as f64).sin() as f32)
            .collect()
    }

    fn amplitude(v: &[f32]) -> f32 {
        (2.0 * v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt()
    }

    #[test]
    fn rate_and_amplitude() {
        for (fin, fout) in [
            (48_761.0, 12_000.0),
            (240_000.0, 48_000.0),
            (12_000.0, 48_000.0),
        ] {
            let mut r = Resampler::new(fin, fout, 5_000.0);
            let mut out = Vec::new();
            // En bloques irregulares, como llega en la práctica.
            let input = tone(fin, 1_000.0, fin as usize);
            for chunk in input.chunks(777) {
                r.process(chunk, &mut out);
            }
            let expected = fout as usize;
            assert!(
                (out.len() as i64 - expected as i64).abs() < 200,
                "{fin}->{fout}: {}",
                out.len()
            );
            let a = amplitude(&out[out.len() / 4..out.len() * 3 / 4]);
            assert!((a - 1.0).abs() < 0.02, "{fin}->{fout}: amplitud {a}");
        }
    }

    #[test]
    fn rejects_above_cutoff() {
        let mut r = Resampler::new(48_000.0, 12_000.0, 4_000.0);
        let mut out = Vec::new();
        r.process(&tone(48_000.0, 9_000.0, 48_000), &mut out);
        assert!(amplitude(&out[2000..]) < 0.01);
    }

    fn iq_tone(rate: u64, hz: f64, n: usize) -> Vec<Complex32> {
        (0..n)
            .map(|i| {
                let a = std::f64::consts::TAU * (hz / rate as f64 * i as f64).fract();
                Complex32::new(a.cos() as f32, a.sin() as f32)
            })
            .collect()
    }

    /// Nivel (dB) de una frecuencia y del resto.
    fn iq_levels(v: &[Complex32], rate: u64, hz: f64) -> (f32, f32) {
        let r = iq_tone(rate, hz, v.len());
        let c = v
            .iter()
            .zip(&r)
            .map(|(a, b)| a * b.conj())
            .sum::<Complex32>()
            / v.len() as f32;
        let rest = v
            .iter()
            .zip(&r)
            .map(|(a, b)| (a - c * b).norm_sqr())
            .sum::<f32>()
            / v.len() as f32;
        (20.0 * c.norm().log10(), 10.0 * rest.max(1e-12).log10())
    }

    #[test]
    fn iq_keeps_the_band_and_rejects_the_rest() {
        for (fin, fout) in [
            (2_500_000, 2_400_000),
            (10_000_000, 2_400_000),
            (2_000_000, 1_024_000),
            (2_400_000, 2_399_983), // sin divisor común
        ] {
            let n = 60_000 * fin as usize / fout as usize;
            for k in [-0.44, -0.1, 0.02, 0.3, 0.44] {
                let hz = k * fout as f64;
                let mut r = IqResampler::new(fin, fout);
                let mut out = Vec::new();
                for c in iq_tone(fin, hz, n).chunks(1_777) {
                    r.process(c, &mut out);
                }
                assert!((out.len() as i64 - 60_000).abs() < 300, "{}", out.len());
                let (tone, rest) = iq_levels(&out[500..], fout, hz);
                assert!(tone.abs() < 0.2, "{fin}->{fout} {k}: {tone} dB");
                assert!(rest < -55.0, "{fin}->{fout} {k}: resto {rest} dB");
            }
        }
        // Lo de afuera de la banda nueva no se cuela.
        let mut r = IqResampler::new(10_000_000, 2_400_000);
        let mut out = Vec::new();
        r.process(&iq_tone(10_000_000, 2_000_000.0, 200_000), &mut out);
        let p = out[500..].iter().map(|z| z.norm_sqr()).sum::<f32>() / (out.len() - 500) as f32;
        assert!(10.0 * p.log10() < -65.0, "{}", 10.0 * p.log10());
    }

    #[test]
    #[ignore = "mide velocidad"]
    fn iq_speed() {
        for (fin, fout) in [(2_500_000u64, 2_400_000u64), (10_000_000, 2_400_000)] {
            let x = iq_tone(fin, 1e5, fin as usize);
            let mut r = IqResampler::new(fin, fout);
            let mut out = Vec::with_capacity(fout as usize);
            let t = std::time::Instant::now();
            for c in x.chunks(16_384) {
                r.process(c, &mut out);
            }
            println!(
                "{fin}->{fout}: {:.1} % de un núcleo",
                t.elapsed().as_secs_f32() * 100.0
            );
        }
    }
}
