//! FFT de la cascada: ventana Blackman-Harris, FFT compleja, potencia en dB,
//! promedio de varias FFT por fila y reordenado para que el centro quede en el medio.

use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::f32::consts::PI;
use std::sync::Arc;

pub struct WaterfallFft {
    size: usize,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    buf: Vec<Complex32>,
    scratch: Vec<Complex32>,
    acc: Vec<f32>,
    count: u32,
    /// Corrige la ganancia de la ventana y el tamaño de la FFT para que 0 dBFS sea un tono a escala completa.
    norm_db: f32,
}

impl WaterfallFft {
    pub fn new(size: usize) -> Self {
        assert!(
            size.is_power_of_two() && size >= 16,
            "fft_size debe ser potencia de dos"
        );
        let fft = FftPlanner::new().plan_fft_forward(size);
        let window = blackman_harris(size);
        let gain: f32 = window.iter().sum::<f32>();
        let scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
        Self {
            size,
            fft,
            window,
            buf: vec![Complex32::default(); size],
            scratch,
            acc: vec![0.0; size],
            count: 0,
            norm_db: -20.0 * gain.log10(),
        }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// Acumula una FFT sobre `samples` (se usan los primeros `size`).
    pub fn push(&mut self, samples: &[Complex32]) {
        let n = self.size.min(samples.len());
        for ((b, s), w) in self.buf.iter_mut().zip(&samples[..n]).zip(&self.window) {
            *b = s * w;
        }
        self.buf[n..].fill(Complex32::default());
        self.fft
            .process_with_scratch(&mut self.buf, &mut self.scratch);
        for (a, c) in self.acc.iter_mut().zip(&self.buf) {
            *a += c.norm_sqr();
        }
        self.count += 1;
    }

    /// Cuántas FFT hay acumuladas desde la última fila.
    pub fn pending(&self) -> u32 {
        self.count
    }

    /// Devuelve la fila promediada en dBFS, con la frecuencia más baja a la izquierda.
    pub fn take_row(&mut self) -> Option<Vec<f32>> {
        if self.count == 0 {
            return None;
        }
        let half = self.size / 2;
        let inv = 1.0 / self.count as f32;
        let mut row = vec![0.0f32; self.size];
        for (i, a) in self.acc.iter().enumerate() {
            let p = (a * inv).max(1e-20);
            // fftshift: los bins negativos (segunda mitad) van primero.
            let j = (i + half) % self.size;
            row[j] = 10.0 * p.log10() + self.norm_db;
        }
        self.acc.fill(0.0);
        self.count = 0;
        Some(row)
    }
}

fn blackman_harris(n: usize) -> Vec<f32> {
    let (a0, a1, a2, a3) = (0.35875f32, 0.48829f32, 0.14128f32, 0.01168f32);
    let m = (n - 1) as f32;
    (0..n)
        .map(|i| {
            let x = 2.0 * PI * i as f32 / m;
            a0 - a1 * x.cos() + a2 * (2.0 * x).cos() - a3 * (3.0 * x).cos()
        })
        .collect()
}

/// Cuantiza dB a `u8`: `db_min` → 0, `db_max` → 255.
pub fn quantize_db(row: &[f32], db_min: f32, db_max: f32) -> Vec<u8> {
    let scale = 255.0 / (db_max - db_min).max(1e-3);
    row.iter()
        .map(|&v| ((v - db_min) * scale).clamp(0.0, 255.0) as u8)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_lands_in_right_bin_at_0dbfs() {
        let n = 1024;
        let mut w = WaterfallFft::new(n);
        // Tono a +1/8 de la tasa de muestreo => bin n/2 + n/8 tras el fftshift.
        let f = 0.125f32;
        let s: Vec<Complex32> = (0..n)
            .map(|i| Complex32::from_polar(1.0, 2.0 * PI * f * i as f32))
            .collect();
        w.push(&s);
        let row = w.take_row().unwrap();
        let (peak, val) = row
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert_eq!(peak, n / 2 + n / 8);
        assert!(val.abs() < 0.5, "pico en {val} dBFS");
        assert!(row[n / 4] < -80.0, "fuera del tono debería haber silencio");
    }

    #[test]
    fn negative_frequency_on_left() {
        let n = 256;
        let mut w = WaterfallFft::new(n);
        let s: Vec<Complex32> = (0..n)
            .map(|i| Complex32::from_polar(1.0, -2.0 * PI * 0.25 * i as f32))
            .collect();
        w.push(&s);
        let row = w.take_row().unwrap();
        let peak = row
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert_eq!(peak, n / 4);
    }

    #[test]
    fn quantize_clamps() {
        assert_eq!(
            quantize_db(&[-200.0, -100.0, 0.0, 50.0], -100.0, 0.0),
            vec![0, 0, 255, 255]
        );
    }
}
