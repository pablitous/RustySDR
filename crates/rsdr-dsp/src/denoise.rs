//! Reducción de ruido para escuchar voz y CW.
//!
//! Junta dos métodos que se equivocan en cosas distintas:
//! - Un filtro espectral: sigue el ruido de cada frecuencia (Gerkmann y Hendriks, 2012) y la baja
//!   según la probabilidad de que ahí haya señal (Ephraim y Malah, 1985; Cohen, 2002).
//! - RNNoise, una red neuronal entrenada con voz. Solo para la voz: a un tono de CW lo borra.

use crate::Complex32;
use crate::fir::lowpass;
use nnnoiseless::DenoiseState;
use rustfft::{Fft, FftPlanner};
use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::sync::Arc;

/// Única tasa de audio que se acepta.
pub const RATE: u32 = 12_000;
/// Retraso que agrega (32 ms).
pub const DELAY: usize = FRAME;

const FRAME: usize = 384;
const HOP: usize = 96;
const BINS: usize = FRAME / 2 + 1;

/// Cuánto bajar el ruido como mucho.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reduction {
    /// Los dB que se pidan.
    Fixed(f32),
    /// Según lo que sobresalga la señal: cuanto más débil, más.
    Auto,
}

pub struct Denoiser {
    spectral: Spectral,
    neural: Option<Neural>,
    /// La ganancia de cada muestra, con el mismo retraso que el audio.
    gains: VecDeque<f32>,
    /// Potencia a la salida de cada método.
    power: [f32; 2],
    a: Vec<f32>,
    b: Vec<f32>,
}

impl Denoiser {
    /// `voice`: usar también la red neuronal.
    pub fn new(voice: bool, reduction: Reduction) -> Self {
        let mut d = Self {
            spectral: Spectral::new(),
            neural: voice.then(Neural::new),
            gains: VecDeque::from(vec![0.0; DELAY]),
            power: [0.0; 2],
            a: Vec::new(),
            b: Vec::new(),
        };
        d.set(reduction);
        d
    }

    pub fn set(&mut self, reduction: Reduction) {
        match reduction {
            Reduction::Fixed(db) => {
                self.spectral.auto = None;
                self.spectral.floor = gain(-db.max(0.0));
            }
            Reduction::Auto if self.spectral.auto.is_none() => {
                self.spectral.auto = Some(Auto::default());
            }
            Reduction::Auto => {}
        }
    }

    /// Los dB que eligió el automático, si está puesto.
    pub fn auto_db(&self) -> Option<f32> {
        self.spectral.auto.as_ref().map(|a| a.db)
    }

    /// Se sintonizó otra cosa: el ruido se mide de nuevo.
    pub fn retune(&mut self) {
        self.spectral.seen = 0;
        if let Some(a) = &mut self.spectral.auto {
            a.peak = Auto::NOTHING;
        }
    }

    /// Limpia `audio`, que llega sin control de ganancia para que el ruido sea parejo, y le aplica
    /// `gains` (una por muestra).
    pub fn process(&mut self, audio: &mut [f32], gains: &[f32]) {
        const SMOOTH: f32 = 1.0 / (0.02 * RATE as f32);
        const LOUDER: f32 = 1.5;
        self.gains.extend(gains);
        self.a.clear();
        self.spectral.process(audio, &mut self.a);
        let level = self.gains.drain(..audio.len());
        self.a.iter_mut().zip(level).for_each(|(x, g)| *x *= g);
        if let Some(n) = &mut self.neural {
            // A la red le llega con el volumen ya acomodado: se entrenó con voz a nivel normal.
            for (x, g) in audio.iter_mut().zip(gains) {
                *x = (*x * g).clamp(-1.0, 1.0);
            }
            self.b.clear();
            n.process(audio, self.spectral.floor, &mut self.b);
            for (x, y) in self.a.iter_mut().zip(&self.b) {
                self.power[0] += (*x * *x - self.power[0]) * SMOOTH;
                self.power[1] += (y * y - self.power[1]) * SMOOTH;
                // A veces la red toma el ruido por voz durante segundos: puede sacar más que el
                // filtro, pero no dejar pasar mucho más que él.
                let limit = (LOUDER * self.power[0] / self.power[1].max(1e-12)).min(1.0);
                *x = 0.5 * (*x + y * limit.sqrt());
            }
        }
        for (x, y) in audio.iter_mut().zip(&self.a) {
            *x = y.clamp(-1.0, 1.0);
        }
    }
}

fn gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Elige cuánto bajar el ruido para que quede a la misma distancia de la señal: a una fuerte casi no
/// hace falta tocarla, y limpiarla de más le saca naturalidad.
struct Auto {
    /// Potencia de cada tramo respecto del ruido, suavizada.
    ratio: f32,
    /// Lo más que sobresalió la señal en los últimos segundos (dB): las pausas al hablar no cuentan.
    peak: f32,
    db: f32,
}

impl Auto {
    /// A cuántos dB de la señal tiene que quedar el ruido.
    const TARGET: f32 = 36.0;
    const RANGE: (f32, f32) = (6.0, 24.0);
    /// Lo que mide cuando hay solo ruido.
    const NOTHING: f32 = -10.0;
    /// Cuánto baja `peak` por segundo.
    const DECAY: f32 = 3.0;

    fn follow(&mut self, ratio: f32) {
        self.ratio += (ratio - self.ratio) * 0.2;
        let now = 10.0 * (self.ratio - 1.0).max(0.1).log10();
        self.peak = now.max(self.peak - Self::DECAY * HOP as f32 / RATE as f32);
        let want = (Self::TARGET - self.peak).clamp(Self::RANGE.0, Self::RANGE.1);
        // De a poco (un cuarto de segundo), para que no se note el cambio.
        self.db += (want - self.db) * 0.03;
    }
}

impl Default for Auto {
    fn default() -> Self {
        Self {
            ratio: 1.0,
            peak: Self::NOTHING,
            db: 15.0,
        }
    }
}

struct Spectral {
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    input: VecDeque<f32>,
    /// Suma de los tramos superpuestos, todavía sin terminar.
    overlap: Vec<f32>,
    ready: VecDeque<f32>,
    pending: usize,
    /// Tramos desde que se empezó a medir el ruido.
    seen: usize,
    noise: [f32; BINS],
    presence: [f32; BINS],
    /// Potencia limpia del tramo anterior.
    clean: [f32; BINS],
    floor: f32,
    auto: Option<Auto>,
    buf: Vec<Complex32>,
    scratch: Vec<Complex32>,
}

impl Spectral {
    /// Tramos que se promedian para la primera medición del ruido.
    const LEARN: usize = 8;

    fn new() -> Self {
        let mut planner = FftPlanner::new();
        let forward = planner.plan_fft_forward(FRAME);
        let inverse = planner.plan_fft_inverse(FRAME);
        let scratch = forward
            .get_inplace_scratch_len()
            .max(inverse.get_inplace_scratch_len());
        Self {
            forward,
            inverse,
            // Raíz de Hann, a la entrada y a la salida.
            window: (0..FRAME)
                .map(|i| (0.5 - 0.5 * (TAU * i as f32 / FRAME as f32).cos()).sqrt())
                .collect(),
            input: VecDeque::from(vec![0.0; FRAME]),
            overlap: vec![0.0; FRAME],
            ready: VecDeque::from(vec![0.0; HOP]),
            pending: 0,
            seen: 0,
            noise: [1e-12; BINS],
            presence: [0.0; BINS],
            clean: [0.0; BINS],
            floor: 0.1,
            auto: None,
            buf: vec![Complex32::default(); FRAME],
            scratch: vec![Complex32::default(); scratch],
        }
    }

    /// Agrega a `out` tantas muestras como entran, con `DELAY` de retraso.
    fn process(&mut self, audio: &[f32], out: &mut Vec<f32>) {
        for &x in audio {
            self.input.pop_front();
            self.input.push_back(x);
            self.pending += 1;
            if self.pending == HOP {
                self.pending = 0;
                self.frame();
            }
            out.extend(self.ready.pop_front());
        }
    }

    fn frame(&mut self) {
        for ((c, x), w) in self.buf.iter_mut().zip(&self.input).zip(&self.window) {
            *c = Complex32::new(x * w, 0.0);
        }
        self.forward
            .process_with_scratch(&mut self.buf, &mut self.scratch);
        let mut power = [0.0; BINS];
        for (p, c) in power.iter_mut().zip(&self.buf) {
            *p = c.norm_sqr() + 1e-14;
        }
        self.follow_noise(&power);
        if let Some(a) = &mut self.auto
            && self.seen >= Self::LEARN
        {
            a.follow(power.iter().sum::<f32>() / self.noise.iter().sum::<f32>());
            self.floor = gain(-a.db);
        }
        let gains = self.gains(&power);
        for (k, g) in gains.into_iter().enumerate() {
            self.buf[k] *= g;
            if k > 0 && k < FRAME / 2 {
                self.buf[FRAME - k] *= g;
            }
        }
        self.inverse
            .process_with_scratch(&mut self.buf, &mut self.scratch);
        // Cada muestra queda cubierta por FRAME/HOP ventanas de Hann, que suman la mitad.
        let scale = 2.0 * HOP as f32 / FRAME as f32 / FRAME as f32;
        for ((o, c), w) in self.overlap.iter_mut().zip(&self.buf).zip(&self.window) {
            *o += c.re * w * scale;
        }
        self.ready.extend(&self.overlap[..HOP]);
        self.overlap.copy_within(HOP.., 0);
        self.overlap[FRAME - HOP..].fill(0.0);
    }

    fn follow_noise(&mut self, power: &[f32; BINS]) {
        // Relación señal a ruido que se espera cuando hay señal: 15 dB.
        const XI: f32 = 31.6;
        if self.seen < Self::LEARN {
            let n = self.seen as f32;
            for (old, p) in self.noise.iter_mut().zip(power) {
                *old = (*old * n + p) / (n + 1.0);
            }
            self.seen += 1;
            return;
        }
        for ((n, seen), &p) in self.noise.iter_mut().zip(&mut self.presence).zip(power) {
            let mut signal = 1.0 / (1.0 + (1.0 + XI) * (-p / *n * XI / (1.0 + XI)).exp());
            *seen = 0.9 * *seen + 0.1 * signal;
            if *seen > 0.99 {
                // Demasiado tiempo seguido con señal: debe ser ruido que subió.
                signal = signal.min(0.99);
            }
            *n = 0.8 * *n + 0.2 * ((1.0 - signal) * p + signal * *n);
        }
    }

    fn gains(&mut self, power: &[f32; BINS]) -> [f32; BINS] {
        let mut xi = [0.0; BINS];
        let mut v = [0.0; BINS];
        for k in 0..BINS {
            let post = (power[k] / self.noise[k]).min(1e4);
            xi[k] = (0.96 * self.clean[k] / self.noise[k] + 0.04 * (post - 1.0).max(0.0))
                .clamp(0.003, 1e6);
            v[k] = post * xi[k] / (1.0 + xi[k]);
        }
        std::array::from_fn(|k| {
            let x = xi[k] / (1.0 + xi[k]);
            let present = (x * (0.5 * exp_integral(v[k].max(1e-6))).exp()).min(1.0);
            self.clean[k] = present * present * power[k];
            // La voz ocupa varias frecuencias vecinas: una suelta suele ser ruido.
            let near = &xi[k.saturating_sub(2)..(k + 3).min(BINS)];
            let local = near.iter().sum::<f32>() / 5.0;
            let likely = ((10.0 * local.log10() + 10.0) / 15.0).clamp(0.03, 0.97);
            let odds = (1.0 - likely) / likely * (1.0 + xi[k]) * (-v[k]).exp();
            let p = 1.0 / (1.0 + odds);
            present.powf(p) * self.floor.powf(1.0 - p)
        })
    }
}

/// Integral exponencial E1 (Abramowitz y Stegun, 5.1.53 y 5.1.56).
fn exp_integral(x: f32) -> f32 {
    let poly = |c: &[f32]| c.iter().fold(0.0, |sum, c| sum * x + c);
    if x <= 1.0 {
        poly(&[
            0.001_078_57,
            -0.009_760_04,
            0.055_199_68,
            -0.249_910_55,
            0.999_991_93,
            -0.577_215_7,
        ]) - x.ln()
    } else {
        (-x).exp() / x * poly(&[1.0, 2.334_733, 0.250_621]) / poly(&[1.0, 3.330_657, 1.681_534])
    }
}

/// RNNoise trabaja a 48 kHz, en tramos de 10 ms.
struct Neural {
    state: Box<DenoiseState<'static>>,
    taps: Vec<f32>,
    up: VecDeque<f32>,
    down: VecDeque<f32>,
    input: Vec<f32>,
    ready: VecDeque<f32>,
    /// El audio sin limpiar, con el mismo retraso que la salida.
    dry: VecDeque<f32>,
}

impl Neural {
    const FACTOR: usize = 4;
    const TAPS: usize = 193;
    /// Lo que tarda la red (un tramo) más los dos filtros, a 12 kHz.
    const OWN_DELAY: usize = (DenoiseState::FRAME_SIZE + Self::TAPS - 1) / Self::FACTOR;

    fn new() -> Self {
        Self {
            state: DenoiseState::new(),
            taps: lowpass(Self::TAPS, 5_400.0 / 48_000.0),
            up: VecDeque::from(vec![0.0; Self::TAPS]),
            down: VecDeque::from(vec![0.0; Self::TAPS]),
            input: Vec::with_capacity(DenoiseState::FRAME_SIZE),
            ready: VecDeque::from(vec![0.0; DELAY - Self::OWN_DELAY]),
            dry: VecDeque::from(vec![0.0; DELAY]),
        }
    }

    fn filter(taps: &[f32], line: &VecDeque<f32>) -> f32 {
        taps.iter().zip(line).map(|(t, x)| t * x).sum()
    }

    fn process(&mut self, audio: &[f32], floor: f32, out: &mut Vec<f32>) {
        let scale = Self::FACTOR as f32 * 32768.0;
        self.dry.extend(audio);
        for &x in audio {
            for i in 0..Self::FACTOR {
                self.up.pop_front();
                self.up.push_back(if i == 0 { x * scale } else { 0.0 });
                self.input.push(Self::filter(&self.taps, &self.up));
            }
            if self.input.len() == DenoiseState::FRAME_SIZE {
                let mut clean = [0.0; DenoiseState::FRAME_SIZE];
                self.state.process_frame(&mut clean, &self.input);
                self.input.clear();
                for (i, y) in clean.into_iter().enumerate() {
                    self.down.pop_front();
                    self.down.push_back(y / 32768.0);
                    if i % Self::FACTOR == 0 {
                        self.ready.push_back(Self::filter(&self.taps, &self.down));
                    }
                }
            }
            let wet = self.ready.pop_front().unwrap_or(0.0);
            let dry = self.dry.pop_front().unwrap_or(0.0);
            // Se deja algo de lo original, así la intensidad también vale para la red.
            out.push(wet + (dry - wet) * floor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, level: f32) -> Vec<f32> {
        let mut s = 1u32;
        let mut next = || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (s >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        (0..n)
            .map(|_| (0..6).map(|_| next()).sum::<f32>() * 1.414 * level)
            .collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// Bloques de tamaño irregular, como llegan de verdad.
    fn run(d: &mut Denoiser, x: &[f32]) -> Vec<f32> {
        let mut out = x.to_vec();
        for block in out.chunks_mut(131) {
            let gains = vec![1.0; block.len()];
            d.process(block, &gains);
        }
        out
    }

    #[test]
    fn exp_integral_matches_tables() {
        for (x, e) in [
            (0.1, 1.822_92),
            (1.0, 0.219_38),
            (2.0, 0.048_90),
            (10.0, 4.157e-6),
        ] {
            assert!((exp_integral(x) / e - 1.0).abs() < 1e-3, "{x}");
        }
    }

    #[test]
    fn noise_goes_down_as_asked() {
        for voice in [false, true] {
            for db in [10.0, 20.0] {
                let x = noise(60_000, 0.05);
                let y = run(&mut Denoiser::new(voice, Reduction::Fixed(db)), &x);
                let got = 20.0 * (rms(&x[24_000..]) / rms(&y[24_000..])).log10();
                assert!((db - 4.0..db + 4.0).contains(&got), "{voice} {db}: {got}");
            }
        }
    }

    /// Algo parecido a alguien hablando, con pausas, a `level` sobre un ruido de 0,01.
    fn talk(n: usize, level: f32) -> Vec<f32> {
        let mut x = noise(n, 0.01);
        for (i, v) in x.iter_mut().enumerate() {
            let t = i as f32 / RATE as f32;
            let on = (t * 2.0).fract() < 0.4 && (t * 0.4).fract() < 0.7;
            for h in 1..20 {
                *v += (TAU * 130.0 * h as f32 * t).sin() * level * f32::from(on);
            }
        }
        x
    }

    #[test]
    fn auto_cleans_weak_signals_more() {
        let mut d = Denoiser::new(true, Reduction::Auto);
        let mut level = |voice: f32| {
            run(&mut d, &talk(12 * RATE as usize, voice));
            d.auto_db().unwrap()
        };
        let (none, weak, strong, gone) = (level(0.0), level(0.02), level(0.1), level(0.0));
        assert!(none > 23.0, "{none}");
        assert!((15.0..22.0).contains(&weak), "{weak}");
        assert!(strong < 10.0, "{strong}");
        // Al irse la señal vuelve a limpiar más.
        assert!(gone > 20.0, "{gone}");
    }

    /// Los dos caminos salen alineados: si no, la mezcla sonaría a eco.
    #[test]
    fn both_paths_have_the_same_delay() {
        let mut x = noise(48_000, 0.0001);
        // Algo parecido a una vocal, con golpes para poder medir el retraso.
        for (i, v) in x.iter_mut().enumerate().skip(12_000) {
            let t = i as f32 / RATE as f32;
            let on = (t * 3.0).fract() < 0.5;
            for h in 1..20 {
                *v += (TAU * 130.0 * h as f32 * t).sin() * 0.03 * f32::from(on);
            }
        }
        let delay = |y: &[f32]| {
            (0..800)
                .max_by_key(|&d| {
                    let c: f32 = x[20_000..40_000]
                        .iter()
                        .zip(&y[20_000 + d..])
                        .map(|(a, b)| a * b)
                        .sum();
                    (c * 1e3) as i64
                })
                .unwrap()
        };
        let mut a = Vec::new();
        let mut s = Spectral::new();
        s.process(&x, &mut a);
        assert_eq!(delay(&a), DELAY);
        let mut b = Vec::new();
        Neural::new().process(&x, 0.0, &mut b);
        assert_eq!(delay(&b), DELAY);
    }

    #[test]
    fn cw_keeps_its_tone() {
        let mut x = noise(60_000, 0.03);
        let clean: Vec<f32> = (0..x.len())
            .map(|i| {
                let on = (i / 800) % 3 == 0;
                (TAU * 700.0 * i as f32 / RATE as f32).sin() * 0.1 * f32::from(on)
            })
            .collect();
        x.iter_mut().zip(&clean).for_each(|(x, c)| *x += c);
        let y = run(&mut Denoiser::new(false, Reduction::Fixed(20.0)), &x);
        let (clean, y) = (&clean[24_000 - DELAY..60_000 - DELAY], &y[24_000..]);
        let error: Vec<f32> = y.iter().zip(clean).map(|(y, c)| y - c).collect();
        let (before, after) = (0.03, rms(&error));
        assert!(after < before * 0.4, "{after}");
    }

    /// Para medir con grabaciones: `NR_IN` y `NR_OUT` son f32 a 12 kHz; `NR_DB`, `NR_VOICE`.
    #[test]
    #[ignore]
    fn cleans_a_file() {
        let var = |k: &str| std::env::var(k).unwrap();
        let raw = std::fs::read(var("NR_IN")).unwrap();
        let mut x: Vec<f32> = raw
            .as_chunks()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let secs = x.len() as f32 / RATE as f32;
        let mut agc = crate::agc::Agc::new(RATE as f32);
        let reduction = match var("NR_DB").as_str() {
            "auto" => Reduction::Auto,
            db => Reduction::Fixed(db.parse().unwrap()),
        };
        let mut d = Denoiser::new(var("NR_VOICE") == "1", reduction);
        let start = std::time::Instant::now();
        for block in x.chunks_mut(131) {
            let mut gains = Vec::new();
            agc.gains(block, &mut gains);
            d.process(block, &gains);
        }
        println!("auto {:?}", d.auto_db());
        println!("cpu {:.2} %", start.elapsed().as_secs_f32() / secs * 100.0);
        let out: Vec<u8> = x.iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(var("NR_OUT"), out).unwrap();
    }
}
