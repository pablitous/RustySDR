//! Receptor simulado: ruido + varias portadoras, para desarrollar y probar sin hardware.

use crate::{DeviceError, SdrDevice};
use num_complex::Complex32;
use rsdr_core::Hz;
use std::f64::consts::TAU;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
enum Modulation {
    None,
    /// Tono de audio en AM (Hz, profundidad).
    Am(f64, f32),
    /// FM con dos tonos alternados cada medio segundo (Hz, Hz, desviación en Hz).
    Fm(f64, f64, f64),
}

struct Carrier {
    /// Desplazamiento respecto del centro como fracción de la tasa de muestreo.
    offset: f64,
    amplitude: f32,
    /// Deriva en fracción de la tasa por segundo (0 = fija).
    drift: f64,
    /// Período de encendido/apagado en segundos (0 = continua), para imitar CW.
    key_period: f64,
    modulation: Modulation,
    phase: f64,
}

pub struct SimulatedDevice {
    sample_rate: f64,
    carriers: Vec<Carrier>,
    rng: u64,
    t: f64,
    started: Option<Instant>,
    produced: u64,
}

impl SimulatedDevice {
    pub fn new() -> Self {
        let c = |offset, amplitude, drift, key_period, modulation| Carrier {
            offset,
            amplitude,
            drift,
            key_period,
            modulation,
            phase: 0.0,
        };
        Self {
            sample_rate: 2_400_000.0,
            carriers: vec![
                c(-0.30, 0.050, 0.0, 0.0, Modulation::None),
                // NFM: tonos de 600 y 900 Hz con 3 kHz de desviación.
                c(-0.12, 0.010, 0.0, 0.0, Modulation::Fm(600.0, 900.0, 3000.0)),
                // CW: portadora que se enciende y apaga.
                c(0.05, 0.020, 0.0, 0.6, Modulation::None),
                c(0.20, 0.004, 0.002, 0.0, Modulation::None),
                // AM: tono de 400 Hz al 50 %.
                c(0.33, 0.030, 0.0, 0.0, Modulation::Am(400.0, 0.5)),
            ],
            rng: 0x9E37_79B9_7F4A_7C15,
            t: 0.0,
            started: None,
            produced: 0,
        }
    }

    /// Normal aproximada (suma de uniformes), suficiente para ruido de fondo.
    fn noise(&mut self) -> f32 {
        let mut s = 0.0f32;
        for _ in 0..4 {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            s += (self.rng >> 40) as f32 / (1u64 << 24) as f32;
        }
        (s - 2.0) * 0.866
    }
}

impl Default for SimulatedDevice {
    fn default() -> Self {
        Self::new()
    }
}

impl SdrDevice for SimulatedDevice {
    fn name(&self) -> String {
        "simulado".into()
    }

    fn configure(&mut self, _center: Hz, sample_rate: Hz) -> Result<(), DeviceError> {
        self.sample_rate = sample_rate.0 as f64;
        self.started = None;
        self.produced = 0;
        Ok(())
    }

    fn read(&mut self, buf: &mut [Complex32]) -> Result<usize, DeviceError> {
        let dt = 1.0 / self.sample_rate;
        let noise_amp = 0.0015f32;
        for s in buf.iter_mut() {
            let mut acc = Complex32::new(self.noise() * noise_amp, self.noise() * noise_amp);
            for c in &mut self.carriers {
                if c.key_period > 0.0 && (self.t / c.key_period).fract() > 0.5 {
                    continue;
                }
                let mut off = c.offset + c.drift * self.t;
                off = (off + 0.5).rem_euclid(1.0) - 0.5;
                let mut amp = c.amplitude;
                match c.modulation {
                    Modulation::None => {}
                    Modulation::Am(f, depth) => {
                        amp *= 1.0 + depth * (TAU * f * self.t).sin() as f32
                    }
                    Modulation::Fm(f1, f2, dev) => {
                        let f = if self.t.fract() < 0.5 { f1 } else { f2 };
                        off += dev * (TAU * f * self.t).sin() / self.sample_rate;
                    }
                }
                c.phase = (c.phase + TAU * off) % TAU;
                acc += Complex32::from_polar(amp, c.phase as f32);
            }
            *s = acc;
            self.t += dt;
        }
        // Ritmo real: no entregar más rápido que la tasa de muestreo.
        let start = *self.started.get_or_insert_with(Instant::now);
        self.produced += buf.len() as u64;
        let due = Duration::from_secs_f64(self.produced as f64 / self.sample_rate);
        if let Some(wait) = due.checked_sub(start.elapsed()) {
            std::thread::sleep(wait);
        }
        Ok(buf.len())
    }
}
