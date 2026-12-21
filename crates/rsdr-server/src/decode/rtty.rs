//! RTTY: teletipo por desplazamiento de frecuencia (FSK) con código Baudot (ITA2).
//!
//! La señal llega centrada en 700 Hz (el tono de CW): se sintoniza el medio de los dos tonos.
//! Dos filtros adaptados de un bit miden marca y espacio, y un receptor asíncrono arma los
//! caracteres a partir del flanco del bit de arranque.

use super::text::TextDecoder;
use std::collections::VecDeque;
use std::f32::consts::TAU;

/// Variante: separación de tonos, velocidad y sentido.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub shift_hz: f32,
    pub baud: f32,
    /// La marca es el tono de abajo (servicios meteorológicos y de prensa); en
    /// radioaficionados es el de arriba.
    pub inverted: bool,
    /// Volver a letras después de un espacio, como hacen los radioaficionados.
    pub unshift_on_space: bool,
}

/// Separación media mínima entre los tonos (0 a 1) para creer que hay señal; el ruido da ~0,4.
const MIN_CONTRAST: f32 = 0.6;
/// Caracteres seguidos bien enmarcados antes de empezar a mostrar.
const LOCK_CHARS: u32 = 3;

pub struct Rtty {
    p: Params,
    /// Muestras por bit.
    bit: f32,
    mark: ToneFilter,
    space: ToneFilter,
    prev: f32,
    /// Muestras desde el flanco de arranque; `None` esperando uno.
    since_start: Option<f32>,
    /// Próximo bit a muestrear (0 = arranque, 1 a 5 = datos, 6 = parada).
    next_bit: u32,
    code: u8,
    contrast: f32,
    figures: bool,
    good: u32,
    /// Caracteres leídos antes de confirmar la señal.
    pending: String,
}

impl Rtty {
    pub fn new(rate: f32, center: f32, p: Params) -> Self {
        let half = if p.inverted { -p.shift_hz } else { p.shift_hz } / 2.0;
        let bit = rate / p.baud;
        Self {
            p,
            bit,
            mark: ToneFilter::new(rate, center + half, bit.round() as usize),
            space: ToneFilter::new(rate, center - half, bit.round() as usize),
            prev: 1.0,
            since_start: None,
            next_bit: 0,
            code: 0,
            contrast: 0.0,
            figures: false,
            good: 0,
            pending: String::new(),
        }
    }

    /// Un carácter completo: lo muestra si la señal es creíble.
    fn finish(&mut self, stop: bool, out: &mut String) {
        if !stop || self.contrast / 7.0 < MIN_CONTRAST {
            self.good = 0;
            self.pending.clear();
            return;
        }
        self.good += 1;
        let Some(c) = self.decode_char() else { return };
        if self.good <= LOCK_CHARS {
            self.pending.push(c);
        } else {
            out.push_str(&self.pending);
            self.pending.clear();
            out.push(c);
        }
    }

    fn decode_char(&mut self) -> Option<char> {
        match self.code {
            0x1f => self.figures = false,
            0x1b => self.figures = true,
            c => {
                let table = if self.figures { FIGURES } else { LETTERS };
                let ch = table[c as usize] as char;
                if ch == ' ' && self.p.unshift_on_space {
                    self.figures = false;
                }
                // Nulo, retorno de carro y campana no se muestran.
                return (ch != '\0').then_some(ch);
            }
        }
        None
    }
}

impl TextDecoder for Rtty {
    fn process(&mut self, audio: &[f32], out: &mut String) {
        for &x in audio {
            let (m, s) = (self.mark.push(x), self.space.push(x));
            let d = (m - s) / (m + s + 1e-9);
            match &mut self.since_start {
                None => {
                    if self.prev > 0.0 && d <= 0.0 {
                        self.since_start = Some(0.0);
                        self.next_bit = 0;
                        self.code = 0;
                        self.contrast = 0.0;
                    }
                }
                Some(t) => {
                    *t += 1.0;
                    if *t >= (self.next_bit as f32 + 0.5) * self.bit {
                        self.contrast += d.abs();
                        let bit = d > 0.0;
                        match self.next_bit {
                            // Falso arranque: un pico de ruido.
                            0 if bit => self.since_start = None,
                            6 => {
                                self.since_start = None;
                                self.finish(bit, out);
                            }
                            // El primer bit de datos es el menos significativo.
                            n if n > 0 => self.code |= (bit as u8) << (n - 1),
                            _ => {}
                        }
                        self.next_bit += 1;
                    }
                }
            }
            self.prev = d;
        }
    }

    fn reset(&mut self) {
        self.since_start = None;
        self.good = 0;
        self.figures = false;
        self.pending.clear();
    }
}

/// Amplitud de un tono sobre la última ventana de un bit.
struct ToneFilter {
    phase: f32,
    step: f32,
    window: VecDeque<(f32, f32)>,
    sum: (f64, f64),
}

impl ToneFilter {
    fn new(rate: f32, freq: f32, len: usize) -> Self {
        Self {
            phase: 0.0,
            step: TAU * freq / rate,
            window: vec![(0.0, 0.0); len].into(),
            sum: (0.0, 0.0),
        }
    }

    fn push(&mut self, x: f32) -> f32 {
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

/// ITA2; `\0` = no se muestra.
const LETTERS: &[u8; 32] = b"\0E\nA SIU\0DRJNFCKTZLWHYPQOBG\0MXV\0";
/// Cifras con los signos de ITA2 (los de EE. UU. difieren en unos pocos).
const FIGURES: &[u8; 32] = b"\x003\n- '87\0$4\0,!:(5+)2#6019?&\0./=\0";

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 12_000.0;
    const HAM: Params = Params {
        shift_hz: 170.0,
        baud: 45.45,
        inverted: false,
        unshift_on_space: true,
    };
    const WEATHER: Params = Params {
        shift_hz: 450.0,
        baud: 50.0,
        inverted: true,
        unshift_on_space: false,
    };

    /// Transmisor: texto a audio, con 1,5 bits de parada y `idle` segundos de marca al principio.
    fn modulate(text: &str, p: Params, center: f32, idle: f32) -> Vec<f32> {
        let mut bits: Vec<(bool, f32)> = vec![(true, idle * p.baud)];
        let mut send = |code: u8| {
            bits.push((false, 1.0));
            bits.extend((0..5).map(|i| (code >> i & 1 == 1, 1.0)));
            bits.push((true, 1.5));
        };
        send(0x1f);
        let mut figures = false;
        for c in text.bytes() {
            let find = |t: &[u8; 32]| t.iter().position(|&x| x == c).map(|i| i as u8);
            let (code, fig) = match (find(LETTERS), find(FIGURES)) {
                (Some(l), Some(_)) => (l, figures),
                (Some(l), None) => (l, false),
                (None, Some(f)) => (f, true),
                _ => panic!("{c}"),
            };
            if fig != figures {
                send(if fig { 0x1b } else { 0x1f });
                figures = fig;
            }
            send(code);
            if c == b' ' && p.unshift_on_space {
                figures = false;
            }
        }
        bits.push((true, 5.0));
        let half = if p.inverted { -p.shift_hz } else { p.shift_hz } / 2.0;
        let (mut out, mut phase, mut end) = (Vec::new(), 0.0f32, 0.0f32);
        for (mark, len) in bits {
            end += len * RATE / p.baud;
            let f = center + if mark { half } else { -half };
            while (out.len() as f32) < end {
                phase = (phase + TAU * f / RATE) % TAU;
                out.push(phase.sin() * 0.3);
            }
        }
        out
    }

    /// Ruido blanco repetible, de varianza `sigma²`.
    fn noise(sigma: f32) -> impl FnMut() -> f32 {
        let mut s = 0x1234_5678_9abc_def0u64;
        move || {
            let sum: f32 = (0..12)
                .map(|_| {
                    s ^= s << 13;
                    s ^= s >> 7;
                    s ^= s << 17;
                    (s >> 40) as f32 / (1u64 << 24) as f32
                })
                .sum();
            (sum - 6.0) * sigma
        }
    }

    fn decode(audio: &[f32], p: Params, center: f32) -> String {
        let mut r = Rtty::new(RATE, center, p);
        let mut out = String::new();
        for b in audio.chunks(240) {
            r.process(b, &mut out);
        }
        out
    }

    #[test]
    fn decodes_ham_and_weather() {
        let text = "CQ CQ DE LU1ABC LU1ABC 599 001 K\nRYRYRYRY ";
        assert_eq!(decode(&modulate(text, HAM, 700.0, 0.5), HAM, 700.0), text);
        let text = "FQEN51 EDZW 211200 10147 20 55\n";
        assert_eq!(
            decode(&modulate(text, WEATHER, 700.0, 0.5), WEATHER, 700.0),
            text
        );
    }

    #[test]
    fn tolerates_noise_and_mistuning() {
        let text = "THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG 0123456789 ";
        let mut n = noise(0.3);
        let audio: Vec<f32> = modulate(text, HAM, 710.0, 0.5)
            .into_iter()
            .map(|x| x + n())
            .collect();
        assert_eq!(decode(&audio, HAM, 700.0), text);
    }

    #[test]
    fn stays_quiet_on_noise() {
        let mut n = noise(0.3);
        let audio: Vec<f32> = (0..RATE as usize * 60).map(|_| n()).collect();
        for p in [HAM, WEATHER] {
            let s = decode(&audio, p, 700.0);
            assert!(s.len() <= 5, "{} caracteres de ruido: {s:?}", s.len());
        }
    }

    /// Grabaciones reales: `RTTY_RAW=archivo.raw` (16 bits, 12 kHz) `RTTY_ARGS=centro,separación,baudios,0|1`.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let raw = std::fs::read(std::env::var("RTTY_RAW").unwrap()).unwrap();
        let args = std::env::var("RTTY_ARGS").unwrap();
        let a: Vec<f32> = args.split(',').map(|x| x.parse().unwrap()).collect();
        let audio: Vec<f32> = raw
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
            .collect();
        let p = Params {
            shift_hz: a[1],
            baud: a[2],
            inverted: a[3] != 0.0,
            unshift_on_space: true,
        };
        println!("<<<{}>>>", decode(&audio, p, a[0]));
    }
}
