//! Oscilador numérico para desplazar la señal en frecuencia.

use num_complex::Complex32;
use std::f64::consts::TAU;

pub struct Shifter {
    phase: f64,
    inc: f64,
}

impl Shifter {
    /// Desplaza `shift_hz` (positivo sube la frecuencia).
    pub fn new(rate: f64, shift_hz: f64) -> Self {
        let mut s = Self {
            phase: 0.0,
            inc: 0.0,
        };
        s.set(rate, shift_hz);
        s
    }

    pub fn set(&mut self, rate: f64, shift_hz: f64) {
        self.inc = TAU * shift_hz / rate;
    }

    pub fn is_zero(&self) -> bool {
        self.inc == 0.0
    }

    pub fn process_in_place(&mut self, data: &mut [Complex32]) {
        if self.inc == 0.0 {
            return;
        }
        // Rotador incremental, renormalizado por bloque para no acumular error.
        let step = Complex32::from_polar(1.0, self.inc as f32);
        let mut rot = Complex32::from_polar(1.0, self.phase as f32);
        for (i, d) in data.iter_mut().enumerate() {
            *d *= rot;
            rot *= step;
            if i % 1024 == 1023 {
                rot /= rot.norm();
            }
        }
        self.phase = (self.phase + self.inc * data.len() as f64) % TAU;
    }
}
