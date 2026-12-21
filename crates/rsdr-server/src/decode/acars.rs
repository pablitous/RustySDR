//! ACARS: mensajes de texto entre los aviones y las aerolíneas, en AM (por ejemplo 131,550 MHz).
//!
//! En el audio van dos tonos, 1200 y 2400 Hz, a 2400 bits por segundo (MSK): vistos desde el medio,
//! 1800 Hz, la fase gira un cuarto de vuelta por bit hacia un lado o hacia el otro. Un lazo sigue
//! la fase y el reloj, como hace acarsdec. Cada letra lleva 7 bits y uno de paridad.

use super::DigitalMode;
use super::wsjt::now_ms;
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::protocol::Decoded;
use std::collections::VecDeque;
use std::f32::consts::{PI, TAU};
use tokio::sync::mpsc;

const SYN: u8 = 0x16;
const SOH: u8 = 0x01;
const STX: u8 = 0x02;
const ETX: u8 = 0x03;
const ETB: u8 = 0x17;
/// Lo más largo que puede ser un bloque, y lo más corto.
const MAX: usize = 240;
const MIN: usize = 13;
/// Letras con la paridad mal que se intentan corregir.
const MAX_WRONG: usize = 3;

/// Lo que dice un bloque.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub mode: char,
    /// Matrícula del avión.
    pub registration: String,
    pub label: String,
    pub block: char,
    /// Del avión a tierra.
    pub downlink: bool,
    /// Número de mensaje y vuelo (solo los que manda el avión).
    pub number: Option<String>,
    pub flight: Option<String>,
    pub text: String,
    /// El mensaje sigue en otro bloque.
    pub more: bool,
}

impl Block {
    /// Desde la letra de modo hasta el final del texto, sin la paridad.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let (&end, body) = bytes.split_last()?;
        if body.len() < MIN - 1 || !matches!(end, ETX | ETB) {
            return None;
        }
        let text = |b: &[u8]| -> String {
            b.iter()
                .filter_map(|&c| match c {
                    b'\n' | b' '..=b'~' => Some(c as char),
                    _ => None,
                })
                .collect()
        };
        let block = body[11] as char;
        let mut out = Self {
            mode: body[0] as char,
            registration: text(&body[1..8]).trim_start_matches('.').trim().into(),
            // El segundo carácter de los que no llevan nada es un DEL.
            label: text(
                &body[9..11]
                    .iter()
                    .map(|&c| if c == 0x7F { b'd' } else { c })
                    .collect::<Vec<_>>(),
            ),
            block,
            downlink: block.is_ascii_digit(),
            more: end == ETB,
            ..Default::default()
        };
        let mut rest = body.get(12..).unwrap_or_default();
        if let Some((&STX, after)) = rest.split_first() {
            rest = after;
        }
        if out.downlink && rest.len() >= 10 {
            let (head, after) = rest.split_at(10);
            out.number = Some(text(&head[..4]));
            out.flight = Some(text(&head[4..]).trim().to_string()).filter(|f| !f.is_empty());
            rest = after;
        }
        out.text = text(rest).trim().to_string();
        Some(out)
    }

    pub fn decoded(self, mode: DigitalMode, freq: u64, time: i64) -> Decoded {
        Decoded {
            mode: mode.name().into(),
            time,
            freq,
            callsign: Some(self.registration.clone()).filter(|r| !r.is_empty()),
            acars: Some(serde_json::json!({
                "registration": self.registration,
                "flight": self.flight,
                "label": self.label,
                "block": self.block.to_string(),
                "mode": self.mode.to_string(),
                "number": self.number,
                "downlink": self.downlink,
                "more": self.more,
            })),
            msg: self.text,
            ..Default::default()
        }
    }
}

/// CRC de 16 bits, con el bit menos importante primero.
pub fn crc(bytes: impl IntoIterator<Item = u8>) -> u16 {
    bytes.into_iter().fold(0, |mut r, b| {
        r ^= u16::from(b);
        for _ in 0..8 {
            r = r >> 1 ^ if r & 1 == 1 { 0x8408 } else { 0 };
        }
        r
    })
}

/// Comprueba un bloque y sus 2 bytes de control, y corrige lo que se pueda.
fn check(block: &mut [u8]) -> bool {
    let body = block.len() - 2;
    // La paridad es impar.
    let wrong: Vec<usize> = (0..body)
        .filter(|&i| block[i].count_ones().is_multiple_of(2))
        .collect();
    if wrong.len() > MAX_WRONG {
        return false;
    }
    // Con la paridad mal en una letra, falla uno de sus 8 bits: se prueban todos.
    for mut choice in 0..8usize.pow(wrong.len() as u32) {
        let mut fixed = block.to_vec();
        for &i in &wrong {
            fixed[i] ^= 1 << (choice % 8);
            choice /= 8;
        }
        let rest = crc(fixed.iter().copied());
        // Sin otros errores, puede haber uno en el control mismo.
        if rest == 0 || wrong.is_empty() && control_error(rest) {
            block.copy_from_slice(&fixed);
            return true;
        }
    }
    false
}

/// Si ese resto es el que deja un solo bit mal en los 2 bytes de control.
fn control_error(rest: u16) -> bool {
    (0..16).any(|i| {
        let e = 1u16 << i;
        crc(e.to_le_bytes()) == rest
    })
}

#[derive(Default)]
enum State {
    /// Busca los caracteres de sincronismo, bit por bit.
    #[default]
    Search,
    /// Ya vino uno: tiene que venir otro, y después el comienzo.
    Synced,
    Start,
    Text(Vec<u8>),
    /// El bloque, y cuántos bytes de control faltan.
    Control(Vec<u8>, u8),
}

/// Audio a bloques comprobados (todavía con la paridad sacada).
pub struct Acars {
    rate: f32,
    /// Fase del oscilador de 1800 Hz, su corrección, y el reloj de bits (en la misma escala).
    phase: f32,
    drift: f32,
    clock: f32,
    history: VecDeque<Complex32>,
    /// Qué parte de la señal trae el próximo bit, y con qué signo.
    turn: u8,
    bits: u8,
    left: u8,
    state: State,
}

impl Acars {
    pub fn new(rate: f32) -> Self {
        Self {
            rate,
            phase: 0.0,
            drift: 0.0,
            clock: 0.0,
            // Cada bit se integra durante dos.
            history: vec![Complex32::default(); (rate / 1200.0).ceil() as usize].into(),
            turn: 0,
            bits: 0,
            left: 1,
            state: State::Search,
        }
    }

    pub fn process(&mut self, audio: impl IntoIterator<Item = f32>, out: &mut Vec<Vec<u8>>) {
        /// Lo que gira 1800 Hz en un bit.
        const BIT: f32 = 1.5 * PI;
        for x in audio {
            let step = TAU * 1800.0 / self.rate + self.drift;
            self.phase = (self.phase + step) % TAU;
            self.history.pop_front();
            self.history
                .push_back(Complex32::from_polar(x, -self.phase));
            self.clock += step;
            if self.clock < BIT - step / 2.0 {
                continue;
            }
            self.clock -= BIT;
            // Filtro adaptado: medio ciclo de 600 Hz, centrado en el bit.
            let late = self.clock / step;
            let middle = self.history.len() as f32 / 2.0 - 0.5;
            let sum: Complex32 = self
                .history
                .iter()
                .enumerate()
                .map(|(i, z)| {
                    let t = i as f32 - middle + late;
                    z * (TAU * 600.0 * t / self.rate).cos().max(0.0)
                })
                .sum();
            let v = sum / (sum.norm() + 1e-9);
            // Los bits van alternados en la parte real y en la imaginaria.
            let (value, error) = if self.turn & 1 == 1 {
                (v.im, -v.re * v.im.signum())
            } else {
                (v.re, v.im * v.re.signum())
            };
            let value = if self.turn & 2 != 0 { -value } else { value };
            self.turn = (self.turn + 1) & 3;
            self.drift = 0.52 * self.drift + 0.48 * 38e-4 * error;
            self.bit(value > 0.0, out);
        }
    }

    fn bit(&mut self, bit: bool, out: &mut Vec<Vec<u8>>) {
        self.bits = self.bits >> 1 | u8::from(bit) << 7;
        self.left -= 1;
        if self.left > 0 {
            return;
        }
        let byte = self.bits;
        self.left = 8;
        self.state = match std::mem::take(&mut self.state) {
            // La señal puede engancharse dada vuelta: se nota en el sincronismo.
            State::Search | State::Synced if byte == !SYN => {
                self.turn ^= 2;
                State::Synced
            }
            State::Search if byte == SYN => State::Synced,
            State::Synced if byte == SYN => State::Start,
            State::Start if byte == SOH => State::Text(Vec::with_capacity(MAX)),
            State::Text(mut block) => {
                block.push(byte);
                if matches!(byte & 0x7F, ETX | ETB) && byte.count_ones() % 2 == 1 {
                    State::Control(block, 2)
                } else if block.len() < MAX {
                    State::Text(block)
                } else {
                    State::Search
                }
            }
            State::Control(mut block, left) => {
                block.push(byte);
                if left > 1 {
                    State::Control(block, left - 1)
                } else {
                    if block.len() >= MIN + 2 && check(&mut block) {
                        block.truncate(block.len() - 2);
                        out.push(block.iter().map(|b| b & 0x7F).collect());
                    }
                    State::Search
                }
            }
            _ => State::Search,
        };
        if matches!(self.state, State::Search) {
            self.left = 1;
        }
    }
}

pub struct AcarsDecoder {
    demod: Acars,
    tx: mpsc::Sender<DspOutput>,
}

impl AcarsDecoder {
    pub fn new(ctx: &super::Context) -> Self {
        Self {
            demod: Acars::new(super::wsjt::RATE as f32),
            tx: ctx.tx.clone(),
        }
    }
}

impl super::Decoder for AcarsDecoder {
    fn audio(&mut self, pcm: &[i16], dial: u64) {
        let mut blocks = Vec::new();
        self.demod
            .process(pcm.iter().map(|&x| f32::from(x) / 32_768.0), &mut blocks);
        for b in blocks.iter().filter_map(|b| Block::parse(b)) {
            let d = b.decoded(DigitalMode::Acars, dial, now_ms());
            // Si el oyente no da abasto, se pierde el mensaje en vez de trabar el audio.
            let _ = self.tx.try_send(DspOutput::Decoded(Box::new(d)));
        }
    }

    fn retune(&mut self) {
        self.demod = Acars::new(super::wsjt::RATE as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::super::fsk::testing::noise;
    use super::*;

    fn odd(c: u8) -> u8 {
        c | u8::from(c.count_ones().is_multiple_of(2)) << 7
    }

    /// Audio de un bloque. `wrong`: bits que se mandan mal.
    fn send(body: &[u8], rate: f32, wrong: &[usize]) -> Vec<f32> {
        let mut bytes: Vec<u8> = vec![0xFF; 16];
        bytes.extend([b'+', b'*', SYN, SYN, SOH].map(odd));
        let coded: Vec<u8> = body.iter().map(|&c| odd(c)).collect();
        let sum = crc(coded.iter().copied()).to_le_bytes();
        let first = bytes.len() * 8;
        bytes.extend(coded);
        bytes.extend(sum);
        bytes.push(0x7F);
        let mut bits: Vec<bool> = bytes
            .iter()
            .flat_map(|b| (0..8).map(move |i| b >> i & 1 == 1))
            .collect();
        wrong.iter().for_each(|&i| bits[first + i] ^= true);
        // 2400 Hz si el bit repite al anterior, 1200 Hz si cambia.
        let mut phase = 0.0;
        let mut before = true;
        let mut out = Vec::new();
        let mut edge = 0.0;
        for b in bits {
            let f = if b == before { 2400.0 } else { 1200.0 };
            before = b;
            edge += rate / 2400.0;
            while (out.len() as f32) < edge {
                phase = (phase + TAU * f / rate) % TAU;
                out.push(0.3 * phase.sin());
            }
        }
        out
    }

    const BODY: &[u8] = b"2.LV-FQBQH11\x02M01AAR1303POSICION 3449S05832W\x03";

    fn hear(audio: &[f32]) -> Vec<Block> {
        let mut a = Acars::new(12_000.0);
        let mut out = Vec::new();
        for c in audio.chunks(240) {
            a.process(c.iter().copied(), &mut out);
        }
        out.iter().map(|b| Block::parse(b).unwrap()).collect()
    }

    #[test]
    fn reads_and_corrects() {
        for (level, wrong, sign) in [
            (0.02, vec![], 1.0),
            (0.06, vec![100], 1.0),
            (0.02, vec![83, 170, 250], -1.0),
            (0.02, vec![BODY.len() * 8 + 3], 1.0),
        ] {
            let mut x = noise(30_000, level);
            for (a, s) in x[4_321..].iter_mut().zip(send(BODY, 12_000.0, &wrong)) {
                *a += sign * s;
            }
            let got = hear(&x);
            assert_eq!(got.len(), 1, "{wrong:?}");
            let b = &got[0];
            assert_eq!(b.registration, "LV-FQB");
            assert_eq!(b.flight.as_deref(), Some("AR1303"));
            assert_eq!(
                (b.label.as_str(), b.number.as_deref()),
                ("H1", Some("M01A"))
            );
            assert_eq!(b.text, "POSICION 3449S05832W");
            assert!(b.downlink && !b.more);
        }
        // Con cuatro letras mal no se arregla: no se muestra nada.
        assert_eq!(hear(&send(BODY, 12_000.0, &[83, 120, 170, 250])), []);
    }

    #[test]
    fn noise_invents_nothing() {
        assert_eq!(hear(&noise(12_000 * 120, 0.2)), []);
    }

    /// `ACARS_FILE`: WAV de 16 bits con uno o varios canales (la de acarsdec, a 12.500 Hz).
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let raw = std::fs::read(std::env::var("ACARS_FILE").unwrap()).unwrap();
        let word = |at: usize| u16::from_le_bytes([raw[at], raw[at + 1]]);
        let channels = word(22) as usize;
        let rate = f32::from(word(24));
        let start = raw.windows(4).position(|w| w == b"data").unwrap() + 8;
        let x: Vec<f32> = raw[start..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| f32::from(i16::from_le_bytes([c[0], c[1]])) / 32_768.0)
            .collect();
        for c in 0..channels {
            let mut out = Vec::new();
            Acars::new(rate).process(x.iter().skip(c).step_by(channels).copied(), &mut out);
            println!("canal {c}: {} mensajes", out.len());
            for b in &out {
                println!("  {:?}", Block::parse(b).unwrap());
            }
        }
    }
}
