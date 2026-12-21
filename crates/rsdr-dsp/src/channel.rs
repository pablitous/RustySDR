//! Saca un canal angosto de la banda del receptor, a la tasa que haga falta.

use crate::fir::{Decimator, smooth_decimation};
use crate::nco::Shifter;
use crate::resample::Resampler;
use num_complex::Complex32;

pub struct Channel {
    shift: Shifter,
    decim: Decimator,
    resample: Option<(Resampler, Resampler)>,
    rate: f64,
    scratch: Vec<Complex32>,
    narrow: Vec<Complex32>,
    parts: [Vec<f32>; 2],
}

impl Channel {
    /// Canal centrado a `offset` Hz del centro. `out_rate` tiene que ser menor que `rate`.
    pub fn new(rate: f64, offset: f64, out_rate: f64, cutoff: f64) -> Self {
        let total = smooth_decimation((rate / (2.5 * out_rate)) as usize);
        let mid = rate / total as f64;
        let part = || Resampler::new(mid, out_rate, cutoff);
        Self {
            shift: Shifter::new(rate, -offset),
            decim: Decimator::new(rate, total, cutoff + 0.1 * out_rate),
            resample: Some((part(), part())),
            rate: out_rate,
            scratch: Vec::new(),
            narrow: Vec::new(),
            parts: Default::default(),
        }
    }

    /// Canal de al menos `width` Hz, a la tasa que resulte de dividir la original por un entero.
    pub fn whole(rate: f64, offset: f64, width: f64) -> Self {
        let total = smooth_decimation((rate / width) as usize);
        Self {
            shift: Shifter::new(rate, -offset),
            decim: Decimator::new(rate, total, 0.4 * rate / total as f64),
            resample: None,
            rate: rate / total as f64,
            scratch: Vec::new(),
            narrow: Vec::new(),
            parts: Default::default(),
        }
    }

    /// Tasa de salida.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    pub fn process(&mut self, iq: &[Complex32], out: &mut Vec<Complex32>) {
        self.scratch.clear();
        self.scratch.extend_from_slice(iq);
        self.shift.process_in_place(&mut self.scratch);
        let Some((re, im)) = &mut self.resample else {
            self.decim.process(&self.scratch, out);
            return;
        };
        self.narrow.clear();
        self.decim.process(&self.scratch, &mut self.narrow);
        let [a, b] = &mut self.parts;
        a.clear();
        b.clear();
        let part: Vec<f32> = self.narrow.iter().map(|z| z.re).collect();
        re.process(&part, a);
        let part: Vec<f32> = self.narrow.iter().map(|z| z.im).collect();
        im.process(&part, b);
        out.extend(
            a.iter()
                .zip(b.iter())
                .map(|(&re, &im)| Complex32::new(re, im)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_channel_and_drops_the_rest() {
        let rate = 2_400_000.0;
        let tone = |f: f64| -> Vec<Complex32> {
            let mut v = vec![Complex32::new(1.0, 0.0); 480_000];
            Shifter::new(rate, f).process_in_place(&mut v);
            v
        };
        for (f, want) in [(302_000.0, 1.0), (330_000.0, 0.0), (-298_000.0, 0.0)] {
            for mut c in [
                Channel::new(rate, 300_000.0, 84_000.0, 9_000.0),
                Channel::whole(rate, 300_000.0, 50_000.0),
            ] {
                let mut out = Vec::new();
                for b in tone(f).chunks(10_007) {
                    c.process(b, &mut out);
                }
                let seconds = out.len() as f64 / c.rate();
                assert!((seconds - 0.2).abs() < 0.005, "{seconds}");
                let level = out[out.len() / 2].norm();
                assert!((level - want).abs() < 0.03, "{f}: {level}");
            }
        }
    }
}
