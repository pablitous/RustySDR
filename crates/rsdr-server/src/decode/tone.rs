//! Filtro adaptado a un tono, para los modos por desplazamiento de frecuencia.

use std::collections::VecDeque;
use std::f32::consts::TAU;

/// Amplitud de un tono sobre la última ventana de un bit.
pub struct ToneFilter {
    phase: f32,
    step: f32,
    window: VecDeque<(f32, f32)>,
    sum: (f64, f64),
}

impl ToneFilter {
    pub fn new(rate: f32, freq: f32, len: usize) -> Self {
        Self {
            phase: 0.0,
            step: TAU * freq / rate,
            window: vec![(0.0, 0.0); len].into(),
            sum: (0.0, 0.0),
        }
    }

    pub fn push(&mut self, x: f32) -> f32 {
        let (sin, cos) = self.phase.sin_cos();
        self.phase = (self.phase + self.step) % TAU;
        let new = (x * cos, x * sin);
        let old = self.window.pop_front().unwrap_or_default();
        self.window.push_back(new);
        self.sum.0 += (new.0 - old.0) as f64;
        self.sum.1 += (new.1 - old.1) as f64;
        self.sum.0.hypot(self.sum.1) as f32
    }
}
