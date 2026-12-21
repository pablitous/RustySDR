//! Remuestreo fraccionario de audio (señal real) con sinc enventanado y tabla interpolada.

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
}
