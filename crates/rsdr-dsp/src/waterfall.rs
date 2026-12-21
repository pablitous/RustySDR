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

/// Espectro del audio, para la cascada chica de los modos digitales: una fila de dB de 0 Hz a la
/// mitad de la tasa cada `size` muestras, promedio de dos FFT que se solapan a la mitad.
pub struct AudioSpectrum {
    fft: WaterfallFft,
    held: Vec<Complex32>,
}

impl AudioSpectrum {
    pub fn new(size: usize) -> Self {
        Self {
            fft: WaterfallFft::new(size),
            held: Vec::with_capacity(size * 2),
        }
    }

    pub fn push(&mut self, pcm: &[i16]) -> Vec<Vec<f32>> {
        let size = self.fft.size();
        self.held
            .extend(pcm.iter().map(|&x| Complex32::new(x as f32 / 32768.0, 0.0)));
        let mut rows = Vec::new();
        while self.held.len() >= size {
            self.fft.push(&self.held[..size]);
            self.held.drain(..size / 2);
            if self.fft.pending() >= 2
                && let Some(row) = self.fft.take_row()
            {
                // Con audio real las dos mitades son iguales: queda la de las frecuencias positivas.
                rows.push(row[size / 2..].to_vec());
            }
        }
        rows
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

/// Potencia (dBFS) que tiene el ruido de fondo en un canal de `low` a `high` Hz alrededor de
/// `offset`, según una fila de la cascada. Mira lo más tranquilo de la zona, así que una señal en
/// el canal o al lado no la cambia.
pub fn channel_noise(row: &[f32], rate: f64, offset: f64, low: i32, high: i32) -> f32 {
    /// Ancho de banda de ruido de la ventana Blackman-Harris, en bins.
    const WINDOW_NOISE: f64 = 2.0;
    /// Se juntan de a varios para que el azar de cada uno no baje el resultado.
    const GROUP: usize = 8;
    let bin = rate / row.len() as f64;
    let width = f64::from(high - low).max(1.0);
    let center = offset + f64::from(low + high) / 2.0;
    let half = (width * 5.0).max(50_000.0).max(bin * 200.0);
    let at = |hz: f64| (((hz + rate / 2.0) / bin).max(0.0) as usize).min(row.len());
    let mut groups: Vec<f32> = row[at(center - half)..at(center + half)]
        .as_chunks::<GROUP>()
        .0
        .iter()
        .map(|c| c.iter().map(|db| 10f32.powf(db / 10.0)).sum::<f32>() / GROUP as f32)
        .collect();
    if groups.is_empty() {
        return -150.0;
    }
    let quarter = groups.len() / 4;
    let (_, floor, _) = groups.select_nth_unstable_by(quarter, f32::total_cmp);
    10.0 * floor.max(1e-20).log10() + (10.0 * (width / (bin * WINDOW_NOISE)).log10()) as f32
}

/// Puntos de la vista general cuando hay zoom.
const OVERVIEW: usize = 1024;

/// Fila reducida a lo que se ve en una pantalla chica: toda la banda con poco detalle y, si hay
/// zoom, la parte visible con el que hace falta. `width` es el ancho en puntos de la pantalla y
/// `lo` y `span` la parte de la banda que muestra, en fracciones.
///
/// Empieza con 16 bytes (LE): largo de la fila original (u32), dónde empieza la parte con detalle
/// (u32), cuántos puntos tiene (u32), y cuántos de la fila original junta cada punto de la vista
/// general y de la parte con detalle (u16 y u16). Siguen los puntos de una y de otra.
pub fn reduce_row(row: &[u8], width: usize, lo: f32, span: f32) -> Vec<u8> {
    let n = row.len();
    let span = span.clamp(1e-3, 1.0);
    let lo = lo.clamp(0.0, 1.0 - span);
    // La mayor reducción que deja al menos un valor por punto de la pantalla.
    let wanted = (width.max(1) as f32 / span) as usize;
    let mut detail = 1;
    while n / (detail * 2) >= wanted && detail < 1 << 15 {
        detail *= 2;
    }
    let coarse = (n / OVERVIEW).max(1);
    let (overview, range) = if span > 0.99 || coarse <= detail {
        (detail, 0..0)
    } else {
        // Un margen a cada lado, para que al arrastrar no se vea borroso enseguida.
        let edge = |x: f32| (x.clamp(0.0, 1.0) * n as f32) as usize / detail * detail;
        let margin = span / 8.0;
        (coarse, edge(lo - margin)..edge(lo + span + margin))
    };
    let mut out = Vec::with_capacity(16 + n / overview + range.len() / detail + 1);
    for x in [n, range.start, range.len() / detail] {
        out.extend_from_slice(&(x as u32).to_le_bytes());
    }
    for x in [overview, detail] {
        out.extend_from_slice(&(x as u16).to_le_bytes());
    }
    // El máximo de cada grupo, para no perder las señales angostas.
    let peak = |c: &[u8]| c.iter().copied().max().unwrap_or(0);
    out.extend(row.chunks(overview).map(peak));
    out.extend(row[range].chunks(detail).map(peak));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_noise_ignores_signals() {
        let (n, rate) = (4096, 1_000_000.0);
        // Ruido blanco de −40 dBFS en toda la banda, con y sin una señal fuerte en el canal.
        let mut seed = 1u32;
        let mut uniform = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32).max(1e-9)
        };
        for tone in [0.0, 0.3f32] {
            let mut w = WaterfallFft::new(n);
            for _ in 0..4 {
                let iq: Vec<Complex32> = (0..n)
                    .map(|i| {
                        let r = (-uniform().ln() * 1e-4).sqrt();
                        let t = 2.0 * PI * 0.1 * i as f32;
                        Complex32::from_polar(r, 2.0 * PI * uniform())
                            + Complex32::from_polar(tone, t)
                    })
                    .collect();
                w.push(&iq);
            }
            let row = w.take_row().unwrap();
            let got = channel_noise(&row, rate, 100_000.0, -5_000, 5_000);
            // 10 kHz de 1 MHz: 20 dB menos que el total.
            assert!((got + 60.0).abs() < 2.0, "{got}");
        }
        // En el borde de la banda no se sale de la fila.
        assert!(channel_noise(&[-100.0; 4096], rate, 5e5, -5_000, 5_000).is_finite());
        assert!(channel_noise(&[-100.0; 4096], rate, 9e5, -5_000, 5_000).is_finite());
    }

    fn header(b: &[u8]) -> [usize; 5] {
        let long = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        let short = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
        [long(0), long(4), long(8), short(12), short(14)]
    }

    #[test]
    fn reduced_row_keeps_narrow_signals() {
        let mut row = vec![10u8; 16_384];
        row[5_000] = 200;
        // Toda la banda en 780 puntos: 1024 valores.
        let b = reduce_row(&row, 780, 0.0, 1.0);
        assert_eq!(header(&b), [16_384, 0, 0, 16, 16]);
        assert_eq!(b.len(), 16 + 1024);
        assert_eq!(b[16 + 5_000 / 16], 200);
        // Zoom 16 alrededor de la señal: el detalle está completo y todo pesa poco.
        let lo = 5_000.0 / 16_384.0 - 1.0 / 32.0;
        let b = reduce_row(&row, 780, lo, 1.0 / 16.0);
        let [_, start, len, overview, detail] = header(&b);
        assert_eq!((overview, detail), (16, 1));
        assert!(b.len() == 16 + 1024 + len && b.len() < 2_500, "{}", b.len());
        assert_eq!(b[16 + 1024 + 5_000 - start], 200);
        assert_eq!(b[16 + 1024 + 5_000 - start + 1], 10);
    }

    #[test]
    fn reduced_row_accepts_any_view() {
        for n in [256, 65_536] {
            for width in [0, 1, 500, 100_000] {
                for (lo, span) in [(-1.0, 5.0), (0.9, 0.0), (1.0, 0.1), (0.3, 0.02)] {
                    let b = reduce_row(&vec![1; n], width, lo, span);
                    let [_, start, len, overview, detail] = header(&b);
                    assert_eq!(b.len(), 16 + n / overview + len);
                    assert!(start + len * detail <= n);
                }
            }
        }
    }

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

    #[test]
    fn audio_spectrum() {
        let tone: Vec<i16> = (0..12_000)
            .map(|i| (8000.0 * (std::f32::consts::TAU * 1500.0 * i as f32 / 12_000.0).sin()) as i16)
            .collect();
        let mut s = AudioSpectrum::new(2048);
        let rows: Vec<_> = tone.chunks(240).flat_map(|c| s.push(c)).collect();
        assert_eq!(rows.len(), 5);
        let row = &rows[2];
        assert_eq!(row.len(), 1024);
        let peak = (0..row.len())
            .max_by(|&a, &b| row[a].total_cmp(&row[b]))
            .unwrap();
        assert_eq!(peak, (1500.0 / 12_000.0 * 2048.0f32).round() as usize);
        assert!(row[peak] - row[100] > 60.0);
    }
}
