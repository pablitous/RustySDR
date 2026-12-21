//! Control automático de ganancia: ataque rápido, caída lenta, con retención.

pub struct Agc {
    rate: f32,
    gain: f32,
    target: f32,
    max_gain: f32,
    attack: f32,
    decay: f32,
    hang: usize,
    hang_count: usize,
    peak: f32,
}

impl Agc {
    pub fn new(rate: f32) -> Self {
        Self {
            rate,
            gain: 1.0,
            target: 0.5,
            max_gain: 10_000.0,
            attack: 1.0 - (-1.0 / (0.002 * rate)).exp(),
            decay: 1.0 - (-1.0 / (0.5 * rate)).exp(),
            hang: (0.25 * rate) as usize,
            hang_count: 0,
            peak: 0.0,
        }
    }

    /// Caída lenta, para los decodificadores: la normal sube el ruido en cada pausa hasta el
    /// nivel de la señal. Empieza de nuevo, así se acomoda enseguida al nivel actual.
    pub fn set_slow(&mut self, slow: bool) {
        let rate = self.rate;
        *self = Self::new(rate);
        if slow {
            self.decay = 1.0 - (-1.0 / (3.0 * rate)).exp();
            self.hang = rate as usize;
        }
    }

    pub fn process_in_place(&mut self, data: &mut [f32]) {
        for x in data.iter_mut() {
            let a = x.abs();
            if a > self.peak {
                self.peak += (a - self.peak) * self.attack.max(0.5);
                self.hang_count = self.hang;
            } else if self.hang_count > 0 {
                self.hang_count -= 1;
            } else {
                self.peak += (a - self.peak) * self.decay;
            }
            let wanted = (self.target / self.peak.max(1e-9)).min(self.max_gain);
            self.gain += (wanted - self.gain) * if wanted < self.gain { 0.5 } else { self.attack };
            *x = (*x * self.gain).clamp(-1.0, 1.0);
        }
    }
}
