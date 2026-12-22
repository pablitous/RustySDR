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

thread_local! { pub static GAIN: std::cell::Cell<f32> = const { std::cell::Cell::new(0.15) }; pub static DECAY: std::cell::Cell<f32> = const { std::cell::Cell::new(0.96) }; }

/// Bits de una señal de dos tonos: uno por bit, de −1 (espacio) a 1 (marca).
pub struct FskBits {
    mark: ToneFilter,
    space: ToneFilter,
    /// Nivel reciente de cada tono: compensa que uno llegue más fuerte que el otro.
    levels: (f32, f32),
    decay: f32,
    /// Muestras por bit, y desde el último bit tomado.
    bit: f32,
    clock: f32,
    /// En qué parte del bit se distinguen mejor los tonos, como la fase de un vector.
    best: (f32, f32),
}

impl FskBits {
    pub fn new(rate: f32, mark: f32, space: f32, baud: f32) -> Self {
        let bit = rate / baud;
        let len = bit.round() as usize;
        Self {
            mark: ToneFilter::new(rate, mark, len),
            space: ToneFilter::new(rate, space, len),
            levels: (0.0, 0.0),
            decay: (-1.0 / (24.0 * bit)).exp(),
            bit,
            clock: 0.0,
            best: (0.0, 0.0),
        }
    }

    pub fn push(&mut self, x: f32) -> Option<f32> {
        let (m, s) = (self.mark.push(x), self.space.push(x));
        self.levels.0 = m.max(self.levels.0 * self.decay);
        self.levels.1 = s.max(self.levels.1 * self.decay);
        // Sin pasarse: en un tono solo, el otro nivel es ruido.
        let top = self.levels.0.max(self.levels.1) * 0.25 + 1e-9;
        let m = m / self.levels.0.max(top);
        let s = s / self.levels.1.max(top);
        let d = m - s;
        // Al terminar un bit la diferencia es máxima, y entre dos distintos pasa por cero.
        let (sin, cos) = (TAU * self.clock / self.bit).sin_cos();
        self.best.0 += d * d * cos;
        self.best.1 += d * d * sin;
        let done = self.clock + 0.5 >= self.bit;
        self.clock += 1.0;
        if !done {
            return None;
        }
        self.clock -= self.bit;
        // Se corrige una parte por vez, y lo acumulado se gira para no corregir dos veces lo mismo.
        let turn = self.best.1.atan2(self.best.0) * 0.5;
        self.clock -= turn / TAU * self.bit;
        let (sin, cos) = turn.sin_cos();
        let (re, im) = self.best;
        let keep = 0.985;
        self.best = (keep * (re * cos + im * sin), keep * (im * cos - re * sin));
        Some(d)
    }
}
