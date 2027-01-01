//! SELCAL: con esto una estación de tierra llama a un avión en particular. Son dos pulsos de un
//! segundo separados por 0,2 s, cada uno con dos tonos a la vez; cada avión tiene su código de
//! cuatro letras. Se oye en HF (USB) y en VHF (AM).

use super::report::{Notice, NoticeDecoder};
use num_complex::Complex32;
use rsdr_core::{Text, text};
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

/// Letras en orden de frecuencia: las 16 de siempre, intercaladas con las que se agregaron en 2016.
const LETTERS: [u8; 32] = *b"ATBUCVDWEXFYGZH1J2K3L4M5P6Q7R8S9";
/// Tono de cada letra: van de a 0,0225 en el logaritmo, desde 312,6 Hz.
fn tone(i: usize) -> f32 {
    10f32.powf(2.495 + 0.0225 * i as f32)
}

/// Transformada: 0,34 s, rellenada con ceros para ubicar mejor los picos.
const WINDOW: usize = 4096;
const FFT: usize = 16_384;
/// Cada cuánto se mira (25 ms).
const HOP: usize = 300;
/// Banda en la que pueden estar los tonos.
const BAND: (f32, f32) = (280.0, 1650.0);
/// Parte de la energía de la banda que tienen que llevarse los dos tonos.
const SHARE: f32 = 0.5;
/// Cuánto puede correrse un tono entre una mirada y la siguiente (Hz).
const STEADY: f32 = 2.0;
/// Miradas seguidas iguales para dar por bueno un pulso, las que puede durar, y las que pueden
/// pasar desde que termina hasta dar por bueno el otro.
const PULSE: usize = 16;
const LONGEST: usize = 60;
const GAP: usize = 44;
/// Error de sintonía que se corrige en BLU (Hz), y lo que puede faltar después (en proporción).
const MISTUNE: i32 = 25;
const TOLERANCE: f32 = 0.006;

pub struct Selcal {
    rate: f32,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    audio: Vec<f32>,
    /// El par de tonos que se está oyendo, desde hace cuántas miradas, y si ya formó un código.
    current: Option<([f32; 2], usize, bool)>,
    /// El primer pulso, y hace cuántas miradas terminó.
    first: Option<([f32; 2], usize)>,
}

impl Selcal {
    pub fn new(rate: f32) -> Self {
        let n = WINDOW as f32;
        Self {
            rate,
            fft: FftPlanner::new().plan_fft_forward(FFT),
            window: (0..WINDOW)
                .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n).cos())
                .collect(),
            audio: Vec::new(),
            current: None,
            first: None,
        }
    }

    /// Los dos tonos que dominan, de menor a mayor.
    fn pair(&self) -> Option<[f32; 2]> {
        let mut x: Vec<Complex32> = self.audio[..WINDOW]
            .iter()
            .zip(&self.window)
            .map(|(a, w)| Complex32::new(a * w, 0.0))
            .collect();
        x.resize(FFT, Complex32::default());
        self.fft.process(&mut x);
        let hz = self.rate / FFT as f32;
        let (lo, hi) = ((BAND.0 / hz) as usize, (BAND.1 / hz) as usize);
        let mut power: Vec<f32> = x[..hi + 2].iter().map(|z| z.norm_sqr()).collect();
        power[..lo].fill(0.0);
        let total: f32 = power.iter().sum();
        if total <= 1e-9 {
            return None;
        }
        // Ancho del pico de la ventana.
        let half = 2 * FFT / WINDOW;
        let mut peaks = [(0.0f32, 0.0f32); 2];
        for p in &mut peaks {
            let i = (lo..=hi).max_by(|&a, &b| power[a].total_cmp(&power[b]))?;
            let around = i.saturating_sub(half).max(1)..(i + half + 1).min(power.len());
            let energy: f32 = power[around.clone()].iter().sum();
            let middle =
                around.clone().map(|k| k as f32 * power[k]).sum::<f32>() / energy.max(1e-12);
            *p = (middle * hz, energy);
            power[around].fill(0.0);
        }
        let [a, b] = peaks;
        // Los dos tienen que ser parecidos: si no, es un tono solo, o voz.
        let good = a.1 + b.1 >= SHARE * total && b.1 >= 0.05 * a.1;
        good.then_some(if a.0 < b.0 { [a.0, b.0] } else { [b.0, a.0] })
    }

    fn look(&mut self, out: &mut Vec<Notice>) {
        let now = self.pair();
        if let Some((_, ago)) = &mut self.first {
            *ago += 1;
            if *ago > GAP {
                self.first = None;
            }
        }
        let near = |a: &[f32; 2], b: &[f32; 2]| (0..2).all(|i| (a[i] - b[i]).abs() < STEADY);
        match (&mut self.current, now) {
            (Some((pair, count, used)), Some(p)) if near(pair, &p) => {
                *count += 1;
                let c = *count as f32;
                (0..2).for_each(|i| pair[i] += (p[i] - pair[i]) / c);
                if *count == PULSE {
                    let second = *pair;
                    if let Some((first, _)) = self.first.take_if(|(f, _)| !near(f, &second)) {
                        *used = true;
                        if let Some(code) = code(first, second) {
                            let mut n = Notice::new(
                                text!("Llamada a un avión", "Call to an aircraft"),
                                &code,
                            );
                            n.field(text!("Código", "Code"), Text::same(&code));
                            out.push(n);
                        }
                    }
                }
            }
            (current, now) => {
                if let Some((pair, count, false)) = current.take()
                    && (PULSE..=LONGEST).contains(&count)
                {
                    self.first = Some((pair, 0));
                }
                *current = now.map(|p| (p, 1, false));
            }
        }
    }
}

/// El código, si los cuatro tonos corresponden a letras distintas.
fn code(first: [f32; 2], second: [f32; 2]) -> Option<String> {
    let heard = [first[0], first[1], second[0], second[1]];
    // En BLU, una frecuencia mal sintonizada corre todos los tonos por igual.
    let (shift, error) = (-MISTUNE..=MISTUNE)
        .map(|d| {
            let worst = heard
                .iter()
                .map(|f| nearest(f - d as f32).1)
                .fold(0.0, f32::max);
            // A igualdad, el menor corrimiento.
            (d, worst + 1e-4 * (d as f32).abs())
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    if error > TOLERANCE {
        return None;
    }
    let mut found = heard.map(|f| LETTERS[nearest(f - shift as f32).0]);
    let mut unique = found.to_vec();
    unique.sort();
    unique.dedup();
    if unique.len() < 4 {
        return None;
    }
    Some(written(&mut found))
}

/// Cómo se escribe: dentro de cada par, las letras en orden y después los números.
fn written(code: &mut [u8; 4]) -> String {
    for pair in code.as_chunks_mut::<2>().0 {
        pair.sort_by_key(|c| (c.is_ascii_digit(), *c));
    }
    let s = String::from_utf8_lossy(code);
    format!("{}-{}", &s[..2], &s[2..])
}

/// Un código escrito por una persona (`abcd`, `AB-CD`), como lo escribe el decodificador.
pub fn normalize(code: &str) -> Option<String> {
    let found: Vec<u8> = code
        .bytes()
        .filter(|c| !matches!(c, b'-' | b' '))
        .map(|c| c.to_ascii_uppercase())
        .collect();
    let mut found: [u8; 4] = found.try_into().ok()?;
    let good = (0..4).all(|i| LETTERS.contains(&found[i]) && !found[..i].contains(&found[i]));
    good.then(|| written(&mut found))
}

/// La letra de tono más parecido, y la diferencia en proporción.
fn nearest(f: f32) -> (usize, f32) {
    (0..32)
        .map(|i| (i, (f / tone(i) - 1.0).abs()))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("hay 32")
}

impl NoticeDecoder for Selcal {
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
        self.first = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::report::testing::{RATE, run};
    use super::super::text::testing::noise;
    use super::*;

    fn send(code: &str, shift: f32, sigma: f32) -> Vec<f32> {
        let letters: Vec<usize> = code
            .bytes()
            .filter(|c| *c != b'-')
            .map(|c| LETTERS.iter().position(|l| *l == c).unwrap())
            .collect();
        let mut out = vec![0.0; 9_123];
        for pair in letters.chunks(2) {
            out.extend((0..RATE as usize).map(|i| {
                pair.iter()
                    .map(|&l| {
                        let f = tone(l) + shift;
                        0.15 * (std::f32::consts::TAU * (f * i as f32 / RATE).fract()).sin()
                    })
                    .sum::<f32>()
            }));
            out.extend([0.0; 2_400]);
        }
        out.extend([0.0; 9_000]);
        let mut n = noise(sigma);
        out.iter_mut().for_each(|x| *x += n());
        out
    }

    #[test]
    fn tones_match_the_standard() {
        for (l, f) in [
            (b'A', 312.6),
            (b'E', 473.2),
            (b'M', 977.2),
            (b'S', 1479.1),
            (b'T', 329.2),
            (b'9', 1557.8),
        ] {
            let i = LETTERS.iter().position(|c| *c == l).unwrap();
            assert!((tone(i) - f).abs() < 0.2, "{} {}", l as char, tone(i));
        }
    }

    #[test]
    fn reads_codes() {
        for (code, shift, sigma) in [
            ("AB-CD", 0.0, 0.0),
            ("GR-LM", 0.0, 0.1),
            ("FS-JQ", 12.0, 0.1),
            ("BK-HP", -15.0, 0.05),
            ("AE-X7", 0.0, 0.05),
        ] {
            let got = run(&mut Selcal::new(RATE), &send(code, shift, sigma));
            let got: Vec<_> = got.iter().map(|n| n.msg.as_str()).collect();
            assert_eq!(got, [code], "corrido {shift}, ruido {sigma}");
        }
    }

    #[test]
    fn noise_invents_nothing() {
        let mut n = noise(0.2);
        let audio: Vec<f32> = (0..12_000 * 60).map(|_| n()).collect();
        assert_eq!(run(&mut Selcal::new(RATE), &audio), []);
    }
}
