//! IQ crudo: un pedazo de la banda sin demodular, para grabarlo y abrirlo después con otro programa. La página
//! arma el archivo; acá se corre a la frecuencia elegida, se filtra y se lleva a una tasa redonda.

use crate::receiver::ReceiverHandle;
use rsdr_dsp::Complex32;
use rsdr_dsp::fir::{Decimator, smooth_decimation};
use rsdr_dsp::nco::Shifter;
use rsdr_dsp::resample::IqResampler;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

/// Anchos que se pueden pedir (kHz): son también las muestras por segundo del archivo.
const WIDTHS: [u32; 7] = [12, 24, 48, 96, 192, 384, 768];

/// Un pedazo de unos 20 ms: pares de 16 bits, y si antes se perdió algo porque la conexión no dio abasto.
pub struct Piece {
    pub gap: bool,
    pub samples: Vec<u8>,
}

/// Una franja de la banda, corrida al centro y con `rate` muestras por segundo.
struct Slice {
    shifter: Shifter,
    decim: Decimator,
    resampler: Option<IqResampler>,
    work: Vec<Complex32>,
    low: Vec<Complex32>,
}

impl Slice {
    fn new(from: u64, offset: f64, rate: u32) -> Self {
        let to = u64::from(rate);
        // Primero la división entera más grande que deje una tasa entera; lo que falte, remuestreando.
        let total = (1..=(from / to).max(1) as usize)
            .rev()
            .find(|&d| from.is_multiple_of(d as u64) && smooth_decimation(d) == d)
            .unwrap_or(1);
        let low = from / total as u64;
        Self {
            shifter: Shifter::new(from as f64, -offset),
            decim: Decimator::new(from as f64, total, f64::from(rate) * 0.45),
            resampler: (low != to).then(|| IqResampler::new(low, to)),
            work: Vec::new(),
            low: Vec::new(),
        }
    }

    fn process(&mut self, iq: &[Complex32], out: &mut Vec<Complex32>) {
        self.work.clear();
        self.work.extend_from_slice(iq);
        self.shifter.process_in_place(&mut self.work);
        match &mut self.resampler {
            Some(r) => {
                self.low.clear();
                self.decim.process(&self.work, &mut self.low);
                r.process(&self.low, out);
            }
            None => self.decim.process(&self.work, out),
        }
    }
}

/// Mientras exista, siguen llegando pedazos.
pub struct IqTap {
    pub freq: u64,
    pub rate: u32,
    /// Centro y tasa del receptor con los que se armó.
    setup: (u64, u64),
    stop: Arc<AtomicBool>,
    out: mpsc::Receiver<Piece>,
}

impl IqTap {
    /// Lo que se puede pedir con ese ancho máximo (kHz).
    pub fn allowed(rate: u32, max_khz: u32) -> bool {
        WIDTHS.iter().any(|w| *w <= max_khz && w * 1000 == rate)
    }

    /// `None` si la franja no entra en la banda del perfil.
    pub fn start(rx: &ReceiverHandle, freq: u64, rate: u32) -> Option<Self> {
        let setup = {
            let s = rx.state();
            let s = s.borrow();
            (s.center_hz, s.sample_rate)
        };
        if !fits(setup, freq, rate) {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, out) = mpsc::channel(64);
        let mut iq = rx.subscribe_iq();
        let stopped = stop.clone();
        std::thread::Builder::new()
            .name(format!("iq-{}", rx.id))
            .spawn(move || {
                let offset = freq as f64 - setup.0 as f64;
                let mut slice = Slice::new(setup.1, offset, rate);
                let size = (rate / 50) as usize;
                let (mut ready, mut gap) = (Vec::new(), false);
                while !stopped.load(Ordering::Acquire) {
                    let block = match iq.blocking_recv() {
                        Ok(b) if b.sample_rate == setup.1 => b,
                        Ok(_) | Err(RecvError::Closed) => return,
                        Err(RecvError::Lagged(_)) => {
                            gap = true;
                            continue;
                        }
                    };
                    slice.process(&block.samples, &mut ready);
                    let whole = ready.len() / size * size;
                    for part in ready[..whole].chunks(size) {
                        let piece = Piece {
                            gap,
                            samples: pack(part),
                        };
                        match tx.try_send(piece) {
                            Ok(()) => gap = false,
                            Err(mpsc::error::TrySendError::Full(_)) => gap = true,
                            Err(mpsc::error::TrySendError::Closed(_)) => return,
                        }
                    }
                    ready.drain(..whole);
                }
            })
            .ok()?;
        Some(Self {
            freq,
            rate,
            setup,
            stop,
            out,
        })
    }

    /// Si el receptor sigue en la misma banda que al empezar.
    pub fn same_band(&self, center_hz: u64, sample_rate: u64) -> bool {
        self.setup == (center_hz, sample_rate)
    }

    /// Es de otro receptor: aunque la banda coincida hay que empezar de nuevo.
    pub fn outdate(&mut self) {
        self.setup = (0, 0);
    }

    pub async fn next(&mut self) -> Option<Piece> {
        self.out.recv().await
    }
}

impl Drop for IqTap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// La parte útil (el 90 %) tiene que entrar en la banda.
fn fits((center, sample_rate): (u64, u64), freq: u64, rate: u32) -> bool {
    freq.abs_diff(center) * 2 + u64::from(rate) * 9 / 10 <= sample_rate
        && u64::from(rate) <= sample_rate
}

fn pack(iq: &[Complex32]) -> Vec<u8> {
    iq.iter()
        .flat_map(|s| [s.re, s.im])
        .flat_map(|v| ((v * 32_767.0).round() as i16).to_le_bytes())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Amplitud de una frecuencia dentro de lo que salió.
    fn level(iq: &[Complex32], rate: f64, freq: f64) -> f32 {
        let sum: Complex32 = iq
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let a = -std::f64::consts::TAU * (freq * i as f64 / rate).fract();
                s * Complex32::from_polar(1.0, a as f32)
            })
            .sum();
        sum.norm() / iq.len() as f32
    }

    #[test]
    fn a_slice_of_the_band_comes_out_centered() {
        for from in [
            250_000u64, 960_000, 1_024_000, 2_048_000, 2_400_000, 3_200_000,
        ] {
            for rate in [12_000u32, 48_000, 192_000] {
                let (offset, tone) = (20_000.0, f64::from(rate) * 0.2);
                let far = offset + f64::from(rate) * 0.8;
                let mut slice = Slice::new(from, offset, rate);
                let mut out = Vec::new();
                let input: Vec<Complex32> = (0..from / 5)
                    .map(|i| {
                        let at = |f: f64| {
                            let a = std::f64::consts::TAU * (f * i as f64 / from as f64).fract();
                            Complex32::from_polar(0.4, a as f32)
                        };
                        // Con 250 kHz la de al lado ya no entra en la banda.
                        let other = if far * 2.0 < from as f64 {
                            at(far)
                        } else {
                            Complex32::default()
                        };
                        at(offset + tone) + other
                    })
                    .collect();
                for c in input.chunks(from as usize / 50) {
                    slice.process(c, &mut out);
                }
                let wanted = rate as usize / 5;
                assert!(
                    out.len().abs_diff(wanted) <= wanted / 50 + 2,
                    "{from} {rate}: {}",
                    out.len()
                );
                let out = &out[out.len() / 4..];
                let rate_f = f64::from(rate);
                let good = level(out, rate_f, tone);
                assert!((good - 0.4).abs() < 0.01, "{from} {rate}: {good}");
                // Los costados doblarían para el otro lado.
                for f in [-tone, 0.8 * rate_f - rate_f] {
                    let bad = level(out, rate_f, f);
                    assert!(bad < 0.4e-2, "{from} {rate} {f}: {bad}");
                }
            }
        }
    }

    #[test]
    fn only_what_fits_and_is_allowed() {
        assert!(IqTap::allowed(48_000, 48) && IqTap::allowed(12_000, 48));
        assert!(
            !IqTap::allowed(96_000, 48)
                && !IqTap::allowed(50_000, 768)
                && !IqTap::allowed(12_000, 0)
        );
        let band = (100_000_000, 1_024_000);
        assert!(fits(band, 100_480_000, 48_000));
        assert!(!fits(band, 100_500_000, 48_000));
        assert!(fits((0, 48_000), 0, 48_000) && !fits((0, 40_000), 0, 48_000));
    }

    #[test]
    fn samples_are_i_then_q() {
        assert_eq!(pack(&[Complex32::new(1.0, -1.0)]), [0xFF, 0x7F, 0x01, 0x80]);
        assert_eq!(pack(&[Complex32::new(2.0, 0.0)])[..2], [0xFF, 0x7F]);
    }
}
