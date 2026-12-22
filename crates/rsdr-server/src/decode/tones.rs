//! Llamadas por tonos en FM: DTMF (los del teléfono) y las de cinco tonos seguidos (ZVEI, CCIR,
//! EEA, EIA), con las que una base llama a un móvil.
//!
//! Los de cinco tonos se distinguen por sus frecuencias y su duración. Primero se arma la lista de
//! tonos que se oyeron y después se ve a qué norma se parece más.

use super::report::{Notice, NoticeDecoder};
use rsdr_core::{Text, text};
use std::f32::consts::TAU;

/// Cada cuánto se mira (5 ms) y cuánto audio (30 ms).
const HOP: usize = 60;
const WINDOW: usize = 360;
const HOP_MS: f32 = 5.0;
/// Frecuencias que se prueban para encontrar el tono.
const GRID: (f32, f32, f32) = (440.0, 2900.0, 12.0);
/// Parte de la energía que tiene que llevarse el tono.
const PURE: f32 = 0.7;
/// Dos miradas son del mismo tono si difieren menos que esto (en proporción).
const SAME: f32 = 0.018;

struct Standard {
    name: &'static str,
    /// Duración de cada tono (ms).
    length: f32,
    /// Tonos de 0 a 9 y de A a F.
    tones: [u16; 16],
    /// La letra que significa «igual que el anterior».
    repeat: char,
}

/// Las tablas son las de multimon-ng.
#[rustfmt::skip]
const STANDARDS: [Standard; 8] = [
    Standard { name: "ZVEI1", length: 70.0, repeat: 'E',
        tones: [2400, 1060, 1160, 1270, 1400, 1530, 1670, 1830, 2000, 2200, 2800, 810, 970, 885, 2600, 680] },
    Standard { name: "ZVEI2", length: 70.0, repeat: 'E',
        tones: [2400, 1060, 1160, 1270, 1400, 1530, 1670, 1830, 2000, 2200, 885, 825, 740, 680, 970, 2600] },
    Standard { name: "PZVEI", length: 70.0, repeat: 'A',
        tones: [2400, 1060, 1160, 1270, 1400, 1530, 1670, 1830, 2000, 2200, 970, 810, 2800, 885, 2400, 680] },
    Standard { name: "DZVEI", length: 70.0, repeat: 'E',
        tones: [2200, 970, 1060, 1160, 1270, 1400, 1530, 1670, 1830, 2000, 825, 740, 2600, 885, 2400, 680] },
    Standard { name: "CCIR", length: 100.0, repeat: 'E',
        tones: [1981, 1124, 1197, 1275, 1358, 1446, 1540, 1640, 1747, 1860, 2400, 930, 2247, 991, 2110, 1055] },
    Standard { name: "CCIR-7", length: 70.0, repeat: 'E',
        tones: [1981, 1124, 1197, 1275, 1358, 1446, 1540, 1640, 1747, 1860, 2400, 930, 2247, 991, 2110, 1055] },
    Standard { name: "EEA", length: 40.0, repeat: 'E',
        tones: [1981, 1124, 1197, 1275, 1358, 1446, 1540, 1640, 1747, 1860, 1055, 930, 2400, 991, 2110, 2247] },
    Standard { name: "EIA", length: 33.0, repeat: 'E',
        tones: [600, 741, 882, 1023, 1164, 1305, 1446, 1587, 1728, 1869, 2151, 2433, 2010, 2292, 459, 1091] },
];

const DTMF_LOW: [f32; 4] = [697.0, 770.0, 852.0, 941.0];
const DTMF_HIGH: [f32; 4] = [1209.0, 1336.0, 1477.0, 1633.0];
const DTMF: [[char; 4]; 4] = [
    ['1', '2', '3', 'A'],
    ['4', '5', '6', 'B'],
    ['7', '8', '9', 'C'],
    ['*', '0', '#', 'D'],
];
/// Miradas seguidas para dar por buena una tecla, y para dar por terminada la marcación (1,5 s).
const KEY: usize = 5;
const DIAL_END: usize = 300;

/// Seno y coseno de una frecuencia sobre la ventana.
struct Probe {
    freq: f32,
    table: Vec<(f32, f32)>,
}

impl Probe {
    fn new(rate: f32, freq: f32) -> Self {
        Self {
            freq,
            table: (0..WINDOW)
                .map(|i| (TAU * (freq * i as f32 / rate).fract()).sin_cos())
                .collect(),
        }
    }

    /// Parte de la energía `total` de la ventana que está en esta frecuencia.
    fn share(&self, x: &[f32], total: f32) -> f32 {
        let (mut s, mut c) = (0.0, 0.0);
        for (x, t) in x.iter().zip(&self.table) {
            s += x * t.0;
            c += x * t.1;
        }
        2.0 * (s * s + c * c) / (WINDOW as f32 * total)
    }
}

pub struct Tones {
    audio: Vec<f32>,
    grid: Vec<Probe>,
    dtmf: [Vec<Probe>; 2],
    /// El tono en curso: frecuencia media y miradas; y los anteriores, con su duración en ms.
    current: Option<(f32, usize)>,
    heard: Vec<(f32, f32)>,
    /// Miradas sin tono.
    silence: usize,
    /// La tecla en curso y cuántas miradas lleva; las ya marcadas, y desde cuándo no hay otra.
    key: Option<(char, usize)>,
    dialed: String,
    longest: usize,
    idle: usize,
}

impl Tones {
    pub fn new(rate: f32) -> Self {
        let count = ((GRID.1 - GRID.0) / GRID.2) as usize;
        let probes = |f: &[f32]| f.iter().map(|&f| Probe::new(rate, f)).collect();
        Self {
            audio: Vec::new(),
            grid: (0..=count)
                .map(|i| Probe::new(rate, GRID.0 + GRID.2 * i as f32))
                .collect(),
            dtmf: [probes(&DTMF_LOW), probes(&DTMF_HIGH)],
            current: None,
            heard: Vec::new(),
            silence: 0,
            key: None,
            dialed: String::new(),
            longest: 0,
            idle: 0,
        }
    }

    fn look(&mut self, out: &mut Vec<Notice>) {
        let x = &self.audio[..WINDOW];
        let mean = x.iter().sum::<f32>() / WINDOW as f32;
        let x: Vec<f32> = x.iter().map(|v| v - mean).collect();
        let total: f32 = x.iter().map(|v| v * v).sum::<f32>().max(1e-9);
        let key = self.key_in(&x, total);
        self.dial(key, out);
        let tone = if key.is_none() {
            self.tone_in(&x, total)
        } else {
            None
        };
        self.follow(tone, out);
    }

    fn key_in(&self, x: &[f32], total: f32) -> Option<char> {
        let best = |probes: &[Probe]| {
            let e: Vec<f32> = probes.iter().map(|p| p.share(x, total)).collect();
            let i = (0..4).max_by(|&a, &b| e[a].total_cmp(&e[b])).unwrap_or(0);
            let second = (0..4).filter(|&k| k != i).map(|k| e[k]).fold(0.0, f32::max);
            (i, e[i], second)
        };
        let (low, l, l2) = best(&self.dtmf[0]);
        let (high, h, h2) = best(&self.dtmf[1]);
        // Los dos con un nivel parecido, y sin otro que les compita.
        let good = l + h > 0.75 && l > 0.12 && h > 0.12 && l2 < 0.35 * l && h2 < 0.35 * h;
        good.then(|| DTMF[low][high])
    }

    fn dial(&mut self, key: Option<char>, out: &mut Vec<Notice>) {
        match (&mut self.key, key) {
            (Some((k, count)), Some(now)) if *k == now => {
                *count += 1;
                self.longest = self.longest.max(*count);
                if *count == KEY {
                    self.dialed.push(now);
                }
            }
            (current, _) => *current = key.map(|k| (k, 1)),
        }
        self.idle = if key.is_some() { 0 } else { self.idle + 1 };
        if self.idle == DIAL_END {
            let keys = std::mem::take(&mut self.dialed);
            let longest = std::mem::take(&mut self.longest);
            // Una tecla suelta y corta puede ser la voz.
            if keys.len() > 1 || (keys.len() == 1 && longest >= 4 * KEY) {
                let mut n = Notice::new(Text::same("DTMF"), &keys);
                n.field(text!("Teclas", "Keys"), Text::same(&keys));
                out.push(n);
            }
        }
    }

    /// La frecuencia del tono que domina.
    fn tone_in(&self, x: &[f32], total: f32) -> Option<f32> {
        let e: Vec<f32> = self.grid.iter().map(|p| p.share(x, total)).collect();
        let i = (0..e.len()).max_by(|&a, &b| e[a].total_cmp(&e[b]))?;
        if e[i] < PURE || i == 0 || i + 1 == e.len() {
            return None;
        }
        // Parábola por los tres puntos más altos.
        let (a, b, c) = (e[i - 1], e[i], e[i + 1]);
        let peak = 0.5 * (a - c) / (a - 2.0 * b + c).min(-1e-6);
        Some(self.grid[i].freq + GRID.2 * peak.clamp(-0.5, 0.5))
    }

    fn follow(&mut self, tone: Option<f32>, out: &mut Vec<Notice>) {
        if let (Some((mean, count)), Some(f)) = (&mut self.current, tone)
            && (f / *mean - 1.0).abs() < SAME
        {
            *count += 1;
            *mean += (f - *mean) / *count as f32;
            self.silence = 0;
            return;
        }
        if let Some((mean, count)) = self.current.take()
            && count >= 2
        {
            // La ventana le come una parte a cada punta.
            let ms = count as f32 * HOP_MS + WINDOW as f32 / 12.0 * 0.4;
            self.heard.push((mean, ms));
        }
        self.current = tone.map(|f| (f, 1));
        self.silence = if tone.is_some() { 0 } else { self.silence + 1 };
        // Entre tono y tono casi no hay pausa.
        if self.silence == 8 || self.heard.len() > 40 {
            let heard = std::mem::take(&mut self.heard);
            out.extend(identify(&heard));
        }
    }
}

/// Las cifras según una norma, y qué tan mal encajan; `None` si no encajan.
fn read(standard: &Standard, heard: &[(f32, f32)]) -> Option<(String, f32)> {
    let mut code = String::new();
    let mut error = 0.0;
    for (k, &(f, ms)) in heard.iter().enumerate() {
        let (i, off) = standard
            .tones
            .iter()
            .enumerate()
            .map(|(i, &t)| (i, (f / f32::from(t) - 1.0).abs()))
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        if off > 0.015 {
            return None;
        }
        let ratio = ms / standard.length;
        // El primero puede ser más largo, para despertar al receptor.
        let ok = ratio > 0.6 && (ratio < 1.45 || k == 0);
        if !ok {
            return None;
        }
        error += off / 0.015 + if k == 0 { 0.0 } else { ratio.ln().abs() };
        let c = char::from_digit(i as u32, 16)?.to_ascii_uppercase();
        code.push(match code.chars().last() {
            Some(before) if c == standard.repeat => before,
            _ => c,
        });
    }
    // Las letras casi no se usan: entre dos que encajan igual, la que da solo números.
    let odd = code.chars().filter(|c| !c.is_ascii_digit()).count();
    Some((code, error / heard.len() as f32 + 0.5 * odd as f32))
}

fn identify(heard: &[(f32, f32)]) -> Option<Notice> {
    if !(5..=8).contains(&heard.len()) {
        return None;
    }
    let mut fits: Vec<(&str, String, f32)> = STANDARDS
        .iter()
        .filter_map(|s| read(s, heard).map(|(c, e)| (s.name, c, e)))
        .collect();
    // Con el mismo puntaje queda la primera de la tabla, que es la más usada.
    fits.sort_by(|a, b| a.2.total_cmp(&b.2));
    let (name, code, error) = fits.first()?;
    if *error > 0.6 {
        return None;
    }
    let mut n = Notice::new(text!("Llamada selectiva", "Selective call"), code);
    n.callee = Some(code.clone());
    n.field(text!("Código", "Code"), Text::same(code));
    n.field(text!("Norma", "Standard"), Text::same(*name));
    // ZVEI1 y DZVEI usan los mismos tonos para otras cifras: no hay forma de saber cuál es.
    let others: Vec<String> = fits[1..]
        .iter()
        .filter(|(_, c, e)| c != code && e - error < 0.2)
        .map(|(n, c, _)| format!("{c} ({n})"))
        .collect();
    if !others.is_empty() {
        n.field(
            text!("También puede ser", "Could also be"),
            Text::same(others.join(", ")),
        );
    }
    Some(n)
}

impl NoticeDecoder for Tones {
    fn process(&mut self, audio: &[f32], out: &mut Vec<Notice>) {
        self.audio.extend_from_slice(audio);
        while self.audio.len() >= WINDOW {
            self.look(out);
            self.audio.drain(..HOP);
        }
    }

    fn reset(&mut self) {
        self.audio.clear();
        self.current = None;
        self.heard.clear();
        self.key = None;
        self.dialed.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::super::report::testing::{RATE, run};
    use super::super::text::testing::noise;
    use super::*;

    fn tone(out: &mut Vec<f32>, freqs: &[f32], ms: f32) {
        let start = out.len();
        out.extend((0..(ms * RATE / 1000.0) as usize).map(|i| {
            freqs
                .iter()
                .map(|f| 0.2 * (TAU * (f * (start + i) as f32 / RATE).fract()).sin())
                .sum::<f32>()
        }));
    }

    fn heard(mut audio: Vec<f32>, sigma: f32) -> Vec<(String, String)> {
        audio.extend([0.0; 24_000]);
        let mut n = noise(sigma);
        audio.iter_mut().for_each(|x| *x += n());
        run(&mut Tones::new(RATE), &audio)
            .into_iter()
            .map(|n| {
                let standard = n.report.fields.get(1).map_or("DTMF", |f| f.1.es.as_str());
                (standard.to_string(), n.msg)
            })
            .collect()
    }

    fn five(standard: &str, digits: &str) -> Vec<f32> {
        let s = STANDARDS.iter().find(|s| s.name == standard).unwrap();
        let mut out = vec![0.0; 5_000];
        for d in digits.chars() {
            let f = s.tones[d.to_digit(16).unwrap() as usize];
            tone(&mut out, &[f32::from(f)], s.length);
        }
        out
    }

    #[test]
    fn reads_five_tone_calls() {
        for (standard, sent, want) in [
            ("ZVEI1", "25703", "25703"),
            ("ZVEI1", "1E348", "11348"),
            ("ZVEI2", "4E902", "44902"),
            ("CCIR", "12E56", "12256"),
            ("EEA", "98765", "98765"),
            ("EIA", "31415", "31415"),
        ] {
            for sigma in [0.0, 0.04] {
                let got = heard(five(standard, sent), sigma);
                assert_eq!(
                    got,
                    [(standard.to_string(), want.to_string())],
                    "ruido {sigma}"
                );
            }
        }
    }

    #[test]
    fn reads_dtmf() {
        let mut x = vec![0.0; 3_000];
        for k in "0800#A".chars() {
            let (r, row) = DTMF
                .iter()
                .enumerate()
                .find(|(_, r)| r.contains(&k))
                .unwrap();
            let c = row.iter().position(|q| *q == k).unwrap();
            tone(&mut x, &[DTMF_LOW[r], DTMF_HIGH[c]], 70.0);
            tone(&mut x, &[], 60.0);
        }
        for sigma in [0.0, 0.05] {
            assert_eq!(
                heard(x.clone(), sigma),
                [("DTMF".to_string(), "0800#A".to_string())]
            );
        }
    }

    #[test]
    fn noise_invents_nothing() {
        let mut n = noise(0.2);
        let x: Vec<f32> = (0..12_000 * 30).map(|_| n()).collect();
        assert_eq!(heard(x, 0.0), []);
    }
}
