//! Lee a la vez todas las estaciones de telegrafía (CW) o de RTTY que haya alrededor de la
//! frecuencia sintonizada, unos 22 kHz para cada lado.
//!
//! En CW la banda se parte en canales de 100 Hz, y en cada uno escucha un lector como el del modo CW.
//! En RTTY primero se buscan en el espectro pares de tonos separados 170 Hz, y se abre un lector para cada uno.

use super::DigitalMode;
use super::cw::{self, Station};
use super::iq::{IqMode, Tuning};
use super::rtty::{Params, Rtty};
use super::text::TextDecoder;
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::Text;
use rsdr_core::protocol::Decoded;
use rsdr_dsp::channel::Channel;
use rsdr_dsp::fir::{FirDecimator, lowpass, taps_for_transition};
use rustfft::{Fft, FftPlanner};
use std::f32::consts::TAU;
use std::sync::Arc;

const RATE: usize = 48_000;
/// Hasta dónde se busca, a cada lado (Hz).
const REACH: f32 = 22_000.0;
/// Lo último de cada estación que se muestra.
const TAIL: usize = 90;
/// Cada cuánto se informa de cada una, como mucho (ms).
const EVERY: i64 = 1_000;

/// Lo que se leyó de una estación.
#[derive(Default)]
struct Line {
    /// Frecuencia, redondeada y fija desde que apareció.
    freq: u64,
    text: String,
    changed: bool,
    reported: i64,
}

impl Line {
    fn add(&mut self, new: &str) {
        for c in new.chars() {
            if !c.is_whitespace() {
                self.text.push(c);
                self.changed = true;
            } else if !self.text.is_empty() && !self.text.ends_with(' ') {
                self.text.push(' ');
                self.changed = true;
            }
        }
        let extra = self.text.chars().count().saturating_sub(4 * TAIL);
        if extra > 0 {
            self.text = self.text.chars().skip(extra).collect();
        }
    }

    fn report(&mut self, mode: DigitalMode, now: i64, out: &mut Vec<DspOutput>) {
        if !self.changed || now - self.reported < EVERY || !believable(&self.text) {
            return;
        }
        self.changed = false;
        self.reported = now;
        let words = self.text.trim_end();
        let skip = words.chars().count().saturating_sub(TAIL);
        out.push(DspOutput::Decoded(Box::new(Decoded {
            mode: mode.name().into(),
            time: now,
            freq: self.freq,
            // La última palabra puede estar por la mitad.
            callsign: self
                .text
                .rfind(' ')
                .and_then(|end| callsign(&words[..end.min(words.len())])),
            msg: words.chars().skip(skip).collect(),
            ..Default::default()
        })));
    }
}

/// El ruido y las interferencias (un RTTY en el de CW) dan letras cortas (E, T, I) o signos que
/// no existen.
fn believable(text: &str) -> bool {
    let letters: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let long = letters.iter().filter(|c| !"ETIANMS_".contains(**c)).count();
    let unknown = letters.iter().filter(|c| **c == '_').count();
    letters.len() >= 6 && long * 3 >= letters.len() && unknown * 8 <= letters.len()
}

/// Indicativo de quien transmite: el que sigue a DE o a CQ, o el que se repite.
fn callsign(text: &str) -> Option<String> {
    let is_call = |w: &&str| {
        let digit = w.rfind(|c: char| c.is_ascii_digit()).unwrap_or(0);
        let tail = w.len() - digit - 1;
        (4..=7).contains(&w.len())
            && (1..=3).contains(&digit)
            && (1..=4).contains(&tail)
            && w.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && w[..digit].chars().any(|c| c.is_ascii_uppercase())
    };
    let words: Vec<&str> = text.split_whitespace().collect();
    let after = |what: &[&str]| {
        let i = words.iter().rposition(|w| what.contains(w))?;
        words[i + 1..].iter().take(3).copied().find(is_call)
    };
    let repeated = || {
        let calls: Vec<&str> = words.iter().copied().filter(is_call).collect();
        calls
            .iter()
            .enumerate()
            .rev()
            .find(|(i, c)| calls[..*i].contains(c))
            .map(|x| *x.1)
    };
    after(&["DE"])
        .or_else(|| after(&["CQ", "TEST"]))
        .or_else(repeated)
        .map(Into::into)
}

/// Canal de 48 kHz alrededor de lo sintonizado, con su frecuencia central.
fn channel(t: Tuning) -> Result<(Channel, f64), Text> {
    if t.rate < 200_000 {
        return Err(rsdr_core::text!(
            "Hace falta un perfil con un ancho de banda de 200 kHz o más.",
            "A profile with a bandwidth of 200 kHz or more is needed."
        ));
    }
    let channel = Channel::new(t.rate as f64, t.offset, RATE as f64, f64::from(REACH));
    Ok((channel, t.center as f64 + t.offset))
}

/// Separación entre canales (Hz) y cuántas muestras de entrada hay por cada una de salida.
const SPACING: usize = 100;
const BINS: usize = RATE / SPACING;
const HOP: usize = RATE / cw::RATE as usize;
/// Cuántas veces más potente tiene que ser una estación para tapar a la de al lado.
const SPLATTER: f32 = 100.0;

pub struct CwSkimmer {
    channel: Channel,
    center: f64,
    x: Vec<Complex32>,
    window: Vec<f32>,
    fft: Arc<dyn Fft<f32>>,
    hops: usize,
    stations: Vec<(f32, Station, Line)>,
}

impl CwSkimmer {
    pub fn new(t: Tuning) -> Result<Self, Text> {
        let (channel, center) = channel(t)?;
        let search = cw::search_fft();
        let half = (REACH / SPACING as f32) as i32;
        Ok(Self {
            channel,
            center,
            x: Vec::new(),
            window: lowpass(2 * BINS - 1, 150.0 / RATE as f32),
            fft: FftPlanner::new().plan_fft_forward(BINS),
            hops: 0,
            stations: (-half..=half)
                .map(|k| {
                    let station = Station::new(search.clone(), 0.55 * SPACING as f32);
                    (k as f32 * SPACING as f32, station, Line::default())
                })
                .collect(),
        })
    }
}

impl IqMode for CwSkimmer {
    fn process(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<DspOutput>) {
        self.channel.process(iq, &mut self.x);
        let mut used = 0;
        let mut bins = vec![Complex32::default(); BINS];
        let mut new = String::new();
        while self.x.len() >= used + self.window.len() {
            bins.fill(Complex32::default());
            for (i, (x, w)) in self.x[used..].iter().zip(&self.window).enumerate() {
                bins[i % BINS] += x * w;
            }
            self.fft.process(&mut bins);
            for (freq, station, line) in &mut self.stations {
                let k = (*freq as i32 / SPACING as i32).rem_euclid(BINS as i32) as usize;
                // La FFT cuenta la fase desde el comienzo de cada ventana.
                let turn = (k * self.hops * HOP % BINS) as f32 / BINS as f32;
                let x = bins[k] * Complex32::from_polar(1.0, -TAU * turn);
                let known = station.freq().is_some();
                new.clear();
                station.push(x, &mut new);
                match station.freq() {
                    Some(f) if !known => {
                        let f = self.center + f64::from(*freq + f);
                        // La misma que se fue hace un rato sigue en su renglón.
                        if (f - line.freq as f64).abs() > 20.0 {
                            *line = Line {
                                freq: (f / 10.0).round() as u64 * 10,
                                ..Default::default()
                            };
                        }
                    }
                    None if known => line.add(" "),
                    _ => {}
                }
                line.add(&new);
            }
            used += HOP;
            self.hops = (self.hops + 1) % BINS;
        }
        self.x.drain(..used);
        for i in 0..self.stations.len() {
            // Los flancos de una muy fuerte se oyen también al lado.
            let near = i.saturating_sub(2)..(i + 3).min(self.stations.len());
            let loudest = self.stations[near].iter().map(|s| s.1.power());
            if loudest.fold(0.0, f32::max) > SPLATTER * self.stations[i].1.power() {
                self.stations[i].2.text.clear();
                continue;
            }
            // Una entre dos canales se oye en los dos: queda la que más se leyó.
            let (freq, length) = (self.stations[i].2.freq, self.stations[i].2.text.len());
            let again = [i.wrapping_sub(1), i + 1].iter().any(|&j| {
                self.stations.get(j).is_some_and(|(_, _, l)| {
                    l.freq.abs_diff(freq) < 40 && (l.text.len(), j) > (length, i)
                })
            });
            if !again {
                self.stations[i].2.report(DigitalMode::CwSkimmer, now, out);
            }
        }
    }
}

/// Puntos de la FFT con la que se buscan las estaciones de RTTY, y cada cuánto se busca.
const POINTS: usize = 8_192;
const SEARCH_EVERY: usize = RATE / 4;
const SHIFT: f32 = 170.0;
/// Nivel de los dos tonos respecto del ruido.
const MIN_TONE: f32 = 6.0;
const MAX_STATIONS: usize = 24;
/// Tasa de audio de cada lector, y dónde queda la señal.
const AUDIO: usize = 2_000;
const TONE: f32 = 700.0;
/// Búsquedas seguidas sin oírla antes de cerrar el lector.
const PATIENCE: u32 = 40;

struct Pair {
    freq: f32,
    phase: f64,
    decimator: FirDecimator,
    tone: f32,
    rtty: Rtty,
    line: Line,
    missing: u32,
}

impl Pair {
    fn new(freq: f32, center: f64) -> Self {
        let taps = lowpass(
            taps_for_transition(300.0 / RATE as f32),
            270.0 / RATE as f32,
        );
        let p = Params {
            shift_hz: SHIFT,
            baud: 45.45,
            inverted: false,
            unshift_on_space: true,
        };
        Self {
            freq,
            phase: 0.0,
            decimator: FirDecimator::new(taps, RATE / AUDIO),
            tone: 0.0,
            rtty: Rtty::new(AUDIO as f32, TONE, p),
            line: Line {
                freq: ((center + f64::from(freq)) / 10.0).round() as u64 * 10,
                ..Default::default()
            },
            missing: 0,
        }
    }

    fn push(&mut self, x: &[Complex32]) {
        let step = std::f64::consts::TAU * f64::from(self.freq) / RATE as f64;
        let mixed: Vec<Complex32> = x
            .iter()
            .map(|z| {
                self.phase = (self.phase + step) % std::f64::consts::TAU;
                z * Complex32::from_polar(1.0, -self.phase as f32)
            })
            .collect();
        let mut base = Vec::new();
        self.decimator.process(&mixed, &mut base);
        let audio: Vec<f32> = base
            .iter()
            .map(|z| {
                self.tone = (self.tone + TAU * TONE / AUDIO as f32) % TAU;
                (z * Complex32::from_polar(1.0, self.tone)).re
            })
            .collect();
        let mut new = String::new();
        self.rtty.process(&audio, &mut new);
        self.line.add(&new);
    }
}

pub struct RttySkimmer {
    channel: Channel,
    center: f64,
    fft: Arc<dyn Fft<f32>>,
    x: Vec<Complex32>,
    /// Desde dónde falta pasar a los lectores.
    fresh: usize,
    /// Potencia promedio de cada punto del espectro.
    power: Vec<f32>,
    pairs: Vec<Pair>,
}

impl RttySkimmer {
    pub fn new(t: Tuning) -> Result<Self, Text> {
        let (channel, center) = channel(t)?;
        Ok(Self {
            channel,
            center,
            fft: FftPlanner::new().plan_fft_forward(POINTS),
            x: Vec::new(),
            fresh: 0,
            power: vec![0.0; POINTS],
            pairs: Vec::new(),
        })
    }

    fn search(&mut self) {
        let mut spectrum: Vec<Complex32> = self.x[self.x.len() - POINTS..]
            .iter()
            .enumerate()
            .map(|(i, z)| z * (1.0 - (TAU * i as f32 / POINTS as f32).cos()))
            .collect();
        self.fft.process(&mut spectrum);
        for (p, z) in self.power.iter_mut().zip(&spectrum) {
            *p += (z.norm_sqr() - *p) * 0.15;
        }
        let bin = RATE as f32 / POINTS as f32;
        let at = |k: i32| k.rem_euclid(POINTS as i32) as usize;
        let last = (REACH / bin) as i32;
        // Cada tono, con lo que lo ensancha la manipulación.
        let near = (22.0 / bin) as i32;
        let level: Vec<f32> = (-last..=last)
            .map(|k| (-near..=near).map(|d| self.power[at(k + d)]).sum())
            .collect();
        let mut sorted = level.clone();
        sorted.sort_by(f32::total_cmp);
        let noise = sorted[sorted.len() / 2] + 1e-20;
        let half = (SHIFT / 2.0 / bin).round() as usize;
        let score = |i: usize| {
            let (a, b) = (level[i - half], level[i + half]);
            // Dos tonos parejos, con un hueco en el medio.
            let alike = a.min(b) * 12.0 > a.max(b);
            if alike && level[i] * 2.0 < a.min(b) {
                (a * b).sqrt() / noise
            } else {
                0.0
            }
        };
        let around = (60.0 / bin) as usize;
        let scores: Vec<f32> = (0..level.len())
            .map(|i| {
                if i < half || i + half >= level.len() {
                    0.0
                } else {
                    score(i)
                }
            })
            .collect();
        for p in &mut self.pairs {
            p.missing += 1;
        }
        // Primero las más fuertes: alrededor de ellas quedan restos que no son otra estación.
        let mut found: Vec<usize> = (0..scores.len())
            .filter(|&i| {
                let window = &scores[i.saturating_sub(around)..(i + around).min(scores.len())];
                scores[i] >= MIN_TONE && window.iter().all(|&o| o <= scores[i])
            })
            .collect();
        found.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
        for i in found {
            let freq = (i as f32 - last as f32) * bin;
            let near = |p: &&mut Pair| (p.freq - freq).abs() < SHIFT / 2.0;
            if let Some(p) = self.pairs.iter_mut().find(near) {
                p.missing = 0;
            } else if self.pairs.len() < MAX_STATIONS {
                self.pairs.push(Pair::new(freq, self.center));
            }
        }
        self.pairs.retain(|p| p.missing < PATIENCE);
    }
}

impl IqMode for RttySkimmer {
    fn process(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<DspOutput>) {
        self.channel.process(iq, &mut self.x);
        while self.x.len() >= self.fresh + SEARCH_EVERY {
            let end = self.fresh + SEARCH_EVERY;
            let rest = self.x.split_off(end);
            for p in &mut self.pairs {
                p.push(&self.x[self.fresh..]);
            }
            if self.x.len() >= POINTS {
                self.search();
                self.x.drain(..self.x.len() - POINTS);
            }
            self.fresh = self.x.len();
            self.x.extend(rest);
        }
        for p in &mut self.pairs {
            p.line.report(DigitalMode::RttySkimmer, now, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::rtty;
    use super::*;

    const WIDE: usize = 240_000;
    const CENTER: u64 = 7_030_000;

    /// Suma una señal de audio (centrada en 700 Hz, a 12 kHz) en `offset`.
    fn add(band: &mut [Complex32], audio: &[f32], offset: f32, level: f32) {
        // Del audio real queda solo el lado positivo, llevado a cero y a la tasa de la banda.
        let taps = lowpass(121, 300.0 / 12_000.0);
        let base: Vec<Complex32> = audio
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                Complex32::from_polar(2.0 * x, -TAU * ((700 * i) % 12_000) as f32 / 12_000.0)
            })
            .collect();
        let clean: Vec<Complex32> = base
            .windows(taps.len())
            .map(|w| w.iter().zip(&taps).map(|(z, t)| z * t).sum())
            .collect();
        for (n, z) in band.iter_mut().enumerate() {
            let i = n / 20;
            let (Some(a), Some(b)) = (clean.get(i), clean.get(i + 1)) else {
                break;
            };
            let v = a + (b - a) * (n % 20) as f32 / 20.0;
            let turn = (f64::from(offset) * n as f64 / WIDE as f64).fract() as f32;
            *z += v * level * Complex32::from_polar(1.0, TAU * turn);
        }
    }

    fn noise(band: &mut [Complex32], sigma: f32) {
        let mut n = super::super::text::testing::noise(sigma);
        for z in band {
            *z += Complex32::new(n(), n());
        }
    }

    fn run(mode: &mut dyn IqMode, band: &[Complex32]) -> Vec<Decoded> {
        let mut out = Vec::new();
        for (i, c) in band.chunks(WIDE / 20).enumerate() {
            mode.process(c, i as i64 * 50, &mut out);
        }
        // Lo último de cada frecuencia.
        let mut list: Vec<Decoded> = Vec::new();
        for o in out {
            let DspOutput::Decoded(d) = o else { continue };
            list.retain(|x| x.freq != d.freq);
            list.push(*d);
        }
        list.sort_by_key(|d| d.freq);
        list
    }

    fn tuning() -> Tuning {
        Tuning {
            center: CENTER,
            rate: WIDE as u64,
            offset: 10_000.0,
        }
    }

    #[test]
    fn reads_every_cw_station() {
        let mut band = vec![Complex32::default(); WIDE * 22];
        let texts = [
            ("CQ CQ DE LU1ABC LU1ABC K", -8_030.0, 22.0),
            ("PY2XYZ PY2XYZ DE LW5DEF 599", 10_050.0, 18.0),
            ("QRL QRL DE CE3GHI CE3GHI PSE", 29_810.0, 28.0),
        ];
        for (text, offset, wpm) in texts {
            let audio = cw::tests::modulate(text, 700.0, wpm, 0.0);
            add(&mut band, &audio, offset, 1.0);
        }
        noise(&mut band, 0.5);
        let list = run(&mut CwSkimmer::new(tuning()).unwrap(), &band);
        let got: Vec<_> = list
            .iter()
            .map(|d| (d.freq, d.callsign.as_deref().unwrap_or("")))
            .collect();
        let expected = [
            (CENTER - 8_030, "LU1ABC"),
            (CENTER + 10_050, "LW5DEF"),
            (CENTER + 29_810, "CE3GHI"),
        ];
        assert_eq!(got.len(), 3, "{list:?}");
        for (g, e) in got.iter().zip(expected) {
            assert!(g.0.abs_diff(e.0) <= 10 && g.1 == e.1, "{list:?}");
        }
        assert_eq!(list[0].msg, texts[0].0);
    }

    #[test]
    fn reads_every_rtty_station() {
        let mut band = vec![Complex32::default(); WIDE * 20];
        let texts = [
            (
                "CQ CQ DE LU1ABC LU1ABC K  CQ CQ DE LU1ABC LU1ABC K",
                -5_000.0,
            ),
            ("PY2XYZ DE LW5DEF LW5DEF UR 599 599 QTH ROSARIO", 14_300.0),
        ];
        for (text, offset) in texts {
            let audio = rtty::tests::modulate(text, rtty::tests::HAM, 700.0, 0.5);
            add(&mut band, &audio, offset, 1.0);
        }
        noise(&mut band, 0.5);
        let list = run(&mut RttySkimmer::new(tuning()).unwrap(), &band);
        assert_eq!(list.len(), 2, "{list:?}");
        assert!(list[0].freq.abs_diff(CENTER - 5_000) <= 20, "{list:?}");
        assert_eq!(list[0].callsign.as_deref(), Some("LU1ABC"));
        assert_eq!(list[1].callsign.as_deref(), Some("LW5DEF"));
    }

    #[test]
    fn noise_invents_nothing() {
        let mut band = vec![Complex32::default(); WIDE * 30];
        noise(&mut band, 0.5);
        assert_eq!(run(&mut CwSkimmer::new(tuning()).unwrap(), &band), []);
        assert_eq!(run(&mut RttySkimmer::new(tuning()).unwrap(), &band), []);
    }

    /// Cuánto procesador usa: `cargo test --release -- --ignored --nocapture skimmer_cpu`.
    #[test]
    #[ignore]
    fn skimmer_cpu() {
        let mut band = vec![Complex32::default(); WIDE * 20];
        noise(&mut band, 0.5);
        let mut modes: [(&str, Box<dyn IqMode>); 2] = [
            ("CW", Box::new(CwSkimmer::new(tuning()).unwrap())),
            ("RTTY", Box::new(RttySkimmer::new(tuning()).unwrap())),
        ];
        for (name, mode) in &mut modes {
            let start = std::time::Instant::now();
            run(mode.as_mut(), &band);
            let used = start.elapsed().as_secs_f64() / 20.0;
            println!("{name}: {:.1} % de un núcleo", used * 100.0);
        }
    }

    #[test]
    fn finds_who_transmits() {
        for (text, call) in [
            ("CQ CQ DE LU1ABC LU1ABC K", Some("LU1ABC")),
            ("CQ TEST W1AW", Some("W1AW")),
            ("PY2XYZ DE EA8ABC 599", Some("EA8ABC")),
            ("UR RST 599 599 QTH MADRYN", None),
            ("9A1AA 9A1AA", Some("9A1AA")),
        ] {
            assert_eq!(callsign(text).as_deref(), call, "{text}");
        }
    }
}
