//! PSK31 y PSK63: texto por inversiones de fase (BPSK diferencial) con código Varicode.
//!
//! La señal llega cerca de 700 Hz. Como es muy angosta no alcanza con sintonizar a mano: al
//! elevarla al cuadrado desaparecen las inversiones y queda una portadora al doble de la
//! frecuencia, que dice dónde está. Después el seguimiento es continuo.

use super::text::TextDecoder;
use num_complex::Complex32;
use rsdr_dsp::fir::{FirDecimator, lowpass, taps_for_transition};
use rustfft::{Fft, FftPlanner};
use std::collections::VecDeque;
use std::f32::consts::TAU;
use std::sync::Arc;

/// Muestras por símbolo después de decimar.
const SPS: usize = 16;
/// Símbolos en los que se busca la señal. Lo que haya en ellos no se pierde: se decodifica.
const SEARCH: usize = 64;
/// Cuánto se puede errar la sintonía, en baudios (37 Hz en PSK31).
const RANGE: f32 = 1.2;
/// Parte de la energía concentrada en la portadora recuperada para creer que hay señal.
const MIN_LINE: f32 = 0.08;
/// Coherencia de fase (0 a 1) para empezar a mostrar y para soltar la señal.
const MIN_COHERENCE: f32 = 0.5;
const LOST_COHERENCE: f32 = 0.3;
/// Coherencia de los bits de un carácter para darlo por bueno.
const GOOD_CHAR: f32 = 0.6;

pub struct Psk {
    phase: f32,
    step: f32,
    decimator: FirDecimator,
    base: Vec<Complex32>,
    /// Últimos [`SEARCH`] símbolos, a [`SPS`] muestras cada uno. Vacío mientras hay señal.
    history: VecDeque<Complex32>,
    since_search: usize,
    fft: Arc<dyn Fft<f32>>,
    signal: Option<Signal>,
}

impl Psk {
    pub fn new(rate: f32, center: f32, baud: f32) -> Self {
        let decim = (rate / baud / SPS as f32).round() as usize;
        // Pasa la señal con su error de sintonía; rechaza lo que se plegaría al decimar.
        let taps = lowpass(
            taps_for_transition(2.0 * baud / rate),
            (RANGE + 1.0) * baud / rate,
        );
        Self {
            phase: 0.0,
            step: -TAU * center / rate,
            decimator: FirDecimator::new(taps, decim),
            base: Vec::new(),
            history: VecDeque::new(),
            since_search: 0,
            fft: FftPlanner::new().plan_fft_forward(2 * SEARCH * SPS),
            signal: None,
        }
    }

    /// Busca una señal en `history`; si la hay, decodifica lo que ya llegó.
    fn search(&mut self, out: &mut String) {
        let Some(step) = find_carrier(&*self.fft, self.history.make_contiguous()) else {
            return;
        };
        let mut signal = Signal::new(step);
        let filtered: Vec<Complex32> = self.history.drain(..).map(|x| signal.filter(x)).collect();
        signal.align(&filtered);
        for z in filtered {
            signal.push(z, out);
        }
        self.signal = Some(signal);
    }
}

impl TextDecoder for Psk {
    fn process(&mut self, audio: &[f32], out: &mut String) {
        let mixed: Vec<Complex32> = audio
            .iter()
            .map(|&x| {
                self.phase = (self.phase + self.step) % TAU;
                Complex32::from_polar(x, self.phase)
            })
            .collect();
        let mut base = std::mem::take(&mut self.base);
        self.decimator.process(&mixed, &mut base);
        for x in base.drain(..) {
            if let Some(signal) = &mut self.signal {
                let z = signal.filter(x);
                signal.push(z, out);
                if signal.lost() {
                    self.signal = None;
                }
                continue;
            }
            self.history.push_back(x);
            self.since_search += 1;
            if self.history.len() > SEARCH * SPS {
                self.history.pop_front();
                if self.since_search >= 8 * SPS {
                    self.since_search = 0;
                    self.search(out);
                }
            }
        }
        self.base = base;
    }

    fn reset(&mut self) {
        self.history.clear();
        self.signal = None;
    }
}

/// Frecuencia (radianes por muestra) de la señal PSK más fuerte.
fn find_carrier(fft: &dyn Fft<f32>, x: &[Complex32]) -> Option<f32> {
    let mut spectrum: Vec<Complex32> = x.iter().map(|&s| s * s).collect();
    let energy: f32 = spectrum.iter().map(|s| s.norm_sqr()).sum();
    // Rellena con ceros: medio casillero de resolución.
    let size = fft.len();
    spectrum.resize(size, Complex32::default());
    fft.process(&mut spectrum);
    // El casillero `k` es el doble de la frecuencia buscada.
    let limit = (2.0 * RANGE / SPS as f32 * size as f32) as i32;
    let level = |k: i32| spectrum[k.rem_euclid(size as i32) as usize].norm_sqr();
    let best = (-limit..=limit).max_by(|&a, &b| level(a).total_cmp(&level(b)))?;
    (level(best) > MIN_LINE * x.len() as f32 * energy)
        .then_some(TAU * best as f32 / size as f32 / 2.0)
}

/// Distancia (en muestras) del centro del símbolo a la que se compara la energía antes y después.
const EDGE: usize = 3;

/// Una señal enganchada.
struct Signal {
    step: f32,
    phase: f32,
    taps: Vec<f32>,
    window: VecDeque<Complex32>,
    /// Últimas muestras filtradas, para corregir el momento de muestreo.
    recent: [Complex32; 2 * EDGE + 1],
    /// Muestras hasta el próximo símbolo.
    wait: usize,
    timing: f32,
    prev: Complex32,
    /// Promedio del giro entre símbolos, al cuadrado: 1 = fase perfecta.
    coherence: Complex32,
    symbols: u32,
    bits: u32,
    last: char,
    /// Suma de coherencias y cantidad de bits del carácter en curso.
    quality: (f32, f32),
    /// Caracteres dudosos: se muestran cuando llega uno bueno, o se descartan si la señal se fue.
    held: String,
}

impl Signal {
    fn new(step: f32) -> Self {
        // Campana de un símbolo y cuarto: rechaza ruido sin mezclar demasiado los vecinos.
        let len = SPS * 5 / 4;
        let taps = (0..len)
            .map(|i| 1.0 - (TAU * (i as f32 + 0.5) / len as f32).cos())
            .collect();
        Self {
            step,
            phase: 0.0,
            taps,
            window: vec![Complex32::default(); len].into(),
            recent: Default::default(),
            wait: 0,
            timing: 0.0,
            prev: Complex32::default(),
            coherence: Complex32::default(),
            symbols: 0,
            bits: 0,
            last: '\0',
            quality: (0.0, 0.0),
            held: String::new(),
        }
    }

    fn filter(&mut self, x: Complex32) -> Complex32 {
        self.phase = (self.phase + self.step) % TAU;
        self.window.pop_front();
        self.window
            .push_back(x * Complex32::from_polar(1.0, -self.phase));
        self.window.iter().zip(&self.taps).map(|(s, t)| s * t).sum()
    }

    /// Elige el momento de muestreo: en las inversiones la señal pasa por cero.
    fn align(&mut self, z: &[Complex32]) {
        let energy = |p: usize| -> f32 { z[p..].iter().step_by(SPS).map(|z| z.norm_sqr()).sum() };
        let best = (0..SPS)
            .max_by(|&a, &b| energy(a).total_cmp(&energy(b)))
            .unwrap_or(0);
        self.wait = best + EDGE;
    }

    fn push(&mut self, z: Complex32, out: &mut String) {
        self.recent.rotate_left(1);
        self.recent[2 * EDGE] = z;
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        let (early, late) = (self.recent[0].norm_sqr(), self.recent[2 * EDGE].norm_sqr());
        self.timing += 0.2 * (late - early) / (late + early + 1e-30);
        let adjust = self.timing.round().clamp(-1.0, 1.0);
        self.timing -= adjust;
        self.wait = (SPS as i32 - 1 + adjust as i32) as usize;
        self.symbol(self.recent[EDGE], out);
    }

    fn symbol(&mut self, z: Complex32, out: &mut String) {
        let turn = z * self.prev.conj();
        self.prev = z;
        self.symbols += 1;
        let unit = turn / (turn.norm() + 1e-30);
        self.coherence += (unit * unit - self.coherence) / self.symbols.min(32) as f32;
        if self.symbols > 16 {
            // Lo que gira de más entre símbolos es error de frecuencia.
            self.step += 0.02 * self.coherence.arg() / 2.0 / SPS as f32;
        }
        if self.symbols <= 2 {
            // El filtro recién se está llenando.
            return;
        }
        // Sin inversión es 1; dos ceros seguidos separan los caracteres.
        self.bits = self.bits << 1 | (turn.re > 0.0) as u32;
        if self.bits == 0 {
            self.quality = (0.0, 0.0);
            return;
        }
        self.quality.0 += (unit * unit).re;
        self.quality.1 += 1.0;
        if self.bits & 3 != 0 {
            return;
        }
        let code = self.bits >> 2;
        self.bits = 0;
        let quality = self.quality.0 / self.quality.1;
        self.quality = (0.0, 0.0);
        let Some(c) = VARICODE.iter().position(|&v| v as u32 == code) else {
            return;
        };
        let c = c as u8 as char;
        // CR, LF o los dos juntos: un solo renglón.
        let prev = std::mem::replace(&mut self.last, c);
        if (prev, c) == ('\r', '\n') {
            return;
        }
        let c = if c == '\r' { '\n' } else { c };
        if c != '\n' && c.is_control() {
            return;
        }
        self.held.push(c);
        if quality >= GOOD_CHAR && self.symbols >= 48 && self.coherence.re >= MIN_COHERENCE {
            out.push_str(&self.held);
            self.held.clear();
        }
    }

    fn lost(&self) -> bool {
        self.symbols >= SEARCH as u32 && self.coherence.re < LOST_COHERENCE
    }
}

/// Varicode: el código de cada carácter ASCII. Ninguno tiene dos ceros seguidos.
#[rustfmt::skip]
const VARICODE: [u16; 128] = [
    0x2ab, 0x2db, 0x2ed, 0x377, 0x2eb, 0x35f, 0x2ef, 0x2fd,
    0x2ff, 0x0ef, 0x01d, 0x36f, 0x2dd, 0x01f, 0x375, 0x3ab,
    0x2f7, 0x2f5, 0x3ad, 0x3af, 0x35b, 0x36b, 0x36d, 0x357,
    0x37b, 0x37d, 0x3b7, 0x355, 0x35d, 0x3bb, 0x2fb, 0x37f,
    0x001, 0x1ff, 0x15f, 0x1f5, 0x1db, 0x2d5, 0x2bb, 0x17f,
    0x0fb, 0x0f7, 0x16f, 0x1df, 0x075, 0x035, 0x057, 0x1af,
    0x0b7, 0x0bd, 0x0ed, 0x0ff, 0x177, 0x15b, 0x16b, 0x1ad,
    0x1ab, 0x1b7, 0x0f5, 0x1bd, 0x1ed, 0x055, 0x1d7, 0x2af,
    0x2bd, 0x07d, 0x0eb, 0x0ad, 0x0b5, 0x077, 0x0db, 0x0fd,
    0x155, 0x07f, 0x1fd, 0x17d, 0x0d7, 0x0bb, 0x0dd, 0x0ab,
    0x0d5, 0x1dd, 0x0af, 0x06f, 0x06d, 0x157, 0x1b5, 0x15d,
    0x175, 0x17b, 0x2ad, 0x1f7, 0x1ef, 0x1fb, 0x2bf, 0x16d,
    0x2df, 0x00b, 0x05f, 0x02f, 0x02d, 0x003, 0x03d, 0x05b,
    0x02b, 0x00d, 0x1eb, 0x0bf, 0x01b, 0x03b, 0x00f, 0x007,
    0x03f, 0x1bf, 0x015, 0x017, 0x005, 0x037, 0x07b, 0x06b,
    0x0df, 0x05d, 0x1d5, 0x2b7, 0x1bb, 0x2b5, 0x2d7, 0x3b5,
];

#[cfg(test)]
mod tests {
    use super::super::text::testing::{RATE, noise, run};
    use super::*;

    const TEXT: &str = "CQ CQ de LU1ABC LU1ABC, Puerto Madryn 599 @ 73! pse K\n";

    /// Transmisor: `idle` símbolos de inversiones, el texto y portadora sin modular al final.
    fn modulate(text: &str, freq: f32, baud: f32, idle: usize) -> Vec<f32> {
        let mut bits = vec![false; idle];
        for c in text.bytes() {
            let code = VARICODE[c as usize];
            let len = 16 - code.leading_zeros();
            bits.extend((0..len).rev().map(|i| code >> i & 1 == 1));
            bits.extend([false, false]);
        }
        bits.extend([true; 20]);
        let mut level = 1.0f32;
        let levels: Vec<f32> = bits
            .iter()
            .map(|&same| {
                level = if same { level } else { -level };
                level
            })
            .collect();
        let sps = (RATE / baud) as usize;
        (0..(levels.len() - 1) * sps)
            .map(|i| {
                let (a, b) = (levels[i / sps], levels[i / sps + 1]);
                let w = 0.5 - 0.5 * (TAU / 2.0 * (i % sps) as f32 / sps as f32).cos();
                (a + (b - a) * w) * 0.3 * (TAU * tone(freq, i)).sin()
            })
            .collect()
    }

    fn tone(freq: f32, i: usize) -> f32 {
        (freq as f64 * i as f64 / RATE as f64 % 1.0) as f32
    }

    fn decode(audio: &[f32], baud: f32) -> String {
        run(&mut Psk::new(RATE, 700.0, baud), audio)
    }

    #[test]
    fn varicode_is_valid() {
        for (i, &c) in VARICODE.iter().enumerate() {
            let bits = format!("{c:b}");
            assert!(!bits.contains("00") && bits.ends_with('1'), "{i}: {bits}");
            assert!(!VARICODE[..i].contains(&c));
        }
    }

    #[test]
    fn decodes_mistuned_signals() {
        for baud in [31.25, 62.5] {
            for off in [-1.0, -0.3, 0.0, 0.13, 1.0] {
                let audio = modulate(TEXT, 700.0 + off * baud, baud, 32);
                assert_eq!(decode(&audio, baud), TEXT, "{baud} baudios, {off}");
            }
        }
    }

    #[test]
    fn tolerates_noise() {
        // SNR de unos −6,5 dB en 2,5 kHz.
        let mut n = noise(0.7);
        let audio: Vec<f32> = modulate(TEXT, 712.0, 31.25, 48)
            .iter()
            .map(|x| x + n())
            .collect();
        assert_eq!(decode(&audio, 31.25), TEXT);
    }

    #[test]
    fn stops_with_the_signal() {
        let mut n = noise(0.2);
        let mut audio = modulate(TEXT, 700.0, 31.25, 48);
        audio.resize(audio.len() + RATE as usize * 20, 0.0);
        let audio: Vec<f32> = audio.iter().map(|x| x + n()).collect();
        let text = decode(&audio, 31.25);
        assert!(text.starts_with(TEXT), "{text:?}");
        // Alguna letra corta puede salir del ruido antes de soltar.
        assert!(text.len() <= TEXT.len() + 3, "{text:?}");
    }

    #[test]
    fn stays_quiet_on_noise_and_carriers() {
        let mut n = noise(0.3);
        let audio: Vec<f32> = (0..RATE as usize * 60).map(|_| n()).collect();
        assert_eq!(decode(&audio, 31.25) + &decode(&audio, 62.5), "");
        let carrier: Vec<f32> = (0..RATE as usize * 10)
            .map(|i| (TAU * tone(705.0, i)).sin() * 0.3)
            .collect();
        assert_eq!(decode(&carrier, 31.25), "");
    }
}
