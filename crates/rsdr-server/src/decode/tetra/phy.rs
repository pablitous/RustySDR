//! La señal de TETRA: π/4-DQPSK a 18.000 símbolos por segundo, en ranuras de 255 símbolos que llegan una detrás de
//! otra. Cada una tiene en el medio una secuencia conocida, que dice qué trae y sirve para seguir el momento y la
//! frecuencia. También está acá la corrección de errores: el desorden, el código convolucional y el control.

use rsdr_dsp::fir::FirDecimator;
use rsdr_dsp::{Complex32, viterbi};
use std::f32::consts::FRAC_PI_4;

/// Símbolos y muestras por segundo.
const BAUD: f64 = 18_000.0;
const SPS: usize = 4;
pub const RATE: f64 = BAUD * SPS as f64;
/// Símbolos de una ranura.
const SLOT: usize = 255;
/// Parecido mínimo de una secuencia conocida: buscándola, y donde ya se la espera.
const FIND: f32 = 0.85;
const EXPECT: f32 = 0.6;
/// Ranuras sin reconocer que se aguantan (unos 0,4 s). Cada una reconocida descuenta dos: el ruido solo acierta algunas.
const PATIENCE: u32 = 30;

const SYNC: &[u8] = b"11000001100111001110100111000001100111";
const NORMAL_1: &[u8] = b"1101000011101001110100";
const NORMAL_2: &[u8] = b"0111101001000011011110";

/// Qué trae una ranura, según su secuencia.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Sincronismo de la red y medio bloque.
    Sync,
    /// Un bloque entero.
    Full,
    /// Dos medios bloques.
    Halves,
}

/// Símbolos de una secuencia, y en qué símbolo de la ranura empieza.
struct Pattern {
    kind: Kind,
    at: usize,
    turns: Vec<Complex32>,
}

impl Pattern {
    fn new(kind: Kind, at: usize, bits: &[u8]) -> Self {
        let turns = bits
            .chunks(2)
            .map(|b| Complex32::from_polar(1.0, turn(b[0] == b'1', b[1] == b'1')))
            .collect();
        Self { kind, at, turns }
    }
}

/// Cuánto gira la fase con cada par de bits.
fn turn(first: bool, second: bool) -> f32 {
    let size = if second { 3.0 } else { 1.0 } * FRAC_PI_4;
    if first { -size } else { size }
}

/// Una ranura: bits blandos (positivo = 1).
pub struct Slot {
    pub kind: Kind,
    pub bits: Vec<f32>,
}

/// Sigue la señal y la corta en ranuras.
pub struct Demod {
    filter: FirDecimator,
    y: Vec<Complex32>,
    /// Muestra desde donde se busca, o donde empieza la próxima ranura (relativas a `y`).
    next: f64,
    locked: bool,
    misses: u32,
    patterns: [Pattern; 3],
}

impl Demod {
    /// Recibe la señal a [`RATE`] muestras por segundo.
    pub fn new() -> Self {
        Self {
            filter: FirDecimator::new(super::super::fsk::rrc(SPS as f64, 0.35), 1),
            y: Vec::new(),
            next: 8.0,
            locked: false,
            misses: 0,
            patterns: [
                Pattern::new(Kind::Sync, 107, SYNC),
                Pattern::new(Kind::Full, 122, NORMAL_1),
                Pattern::new(Kind::Halves, 122, NORMAL_2),
            ],
        }
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    /// Entrega las ranuras completas, en orden; la que no se reconoce llega como `None`.
    pub fn push(&mut self, iq: &[Complex32], mut out: impl FnMut(Option<Slot>)) {
        self.filter.process(iq, &mut self.y);
        // Lo que ocupa una ranura, con lo que hace falta alrededor para medir entre muestras.
        let whole = (SLOT * SPS + 12) as f64;
        while self.next + whole < self.y.len() as f64 {
            if !self.locked {
                self.search();
                continue;
            }
            let (at, best, quality) = self.expected();
            self.next = at + (SLOT * SPS) as f64;
            if quality > EXPECT {
                self.misses = self.misses.saturating_sub(2);
                out(Some(self.read(at, &self.patterns[best])));
            } else {
                self.misses += 1;
                self.locked = self.misses < PATIENCE;
                out(None);
            }
        }
        let used = (self.next as usize).saturating_sub(8).min(self.y.len());
        self.y.drain(..used);
        self.next -= used as f64;
    }

    /// Prueba si en `next` empieza una ranura de sincronismo.
    fn search(&mut self) {
        let sync = &self.patterns[0];
        let here = |at: f64| self.alike(at, sync).0;
        let at = self.next;
        if here(at) > FIND && here(at) >= here(at - 1.0) && here(at) > here(at + 1.0) {
            let at = self.refine(at, sync);
            // Que se parezca no alcanza: el bloque de sincronismo tiene que estar sano.
            let slot = self.read(at, sync);
            if sync_block(&slot).is_some() {
                (self.locked, self.misses, self.next) = (true, 0, at);
                return;
            }
        }
        self.next += 1.0;
    }

    /// La mejor de las secuencias donde se la espera: dónde empieza la ranura, cuál es y cuánto se parece.
    fn expected(&self) -> (f64, usize, f32) {
        let mut best = (self.next, 0, 0.0);
        for (i, p) in self.patterns.iter().enumerate() {
            for step in -2..=2 {
                let at = self.next + f64::from(step) * 0.5;
                let q = self.alike(at, p).0;
                if q > best.2 {
                    best = (at, i, q);
                }
            }
        }
        // De a poco: el ruido mueve el máximo de una ranura a otra.
        let at = self.refine(best.0, &self.patterns[best.1]);
        let moved = (at - self.next).clamp(-1.0, 1.0);
        let at = if best.2 > EXPECT {
            self.next + 0.3 * moved
        } else {
            self.next
        };
        (at, best.1, best.2)
    }

    /// El vértice de la parábola que pasa por tres puntos.
    fn refine(&self, at: f64, p: &Pattern) -> f64 {
        let [a, b, c] = [-1.0, 0.0, 1.0].map(|d| self.alike(at + d, p).0);
        let bend = a - 2.0 * b + c;
        if bend < 0.0 {
            at + f64::from((0.5 * (a - c) / bend).clamp(-1.0, 1.0))
        } else {
            at
        }
    }

    /// Cuánto se parece a una secuencia (0 a 1) la ranura que empieza en `at`, y cuánto gira de más por símbolo.
    fn alike(&self, at: f64, p: &Pattern) -> (f32, f32) {
        let mut before = self.sample(at + ((p.at - 1) * SPS) as f64);
        let (mut sum, mut power) = (Complex32::default(), 1e-20);
        for (i, t) in p.turns.iter().enumerate() {
            let now = self.sample(at + ((p.at + i) * SPS) as f64);
            let d = now * before.conj();
            sum += d * t.conj();
            power += d.norm();
            before = now;
        }
        (sum.norm() / power, sum.arg())
    }

    fn read(&self, at: f64, p: &Pattern) -> Slot {
        let mut before = self.sample(at - SPS as f64);
        let turns: Vec<Complex32> = (0..SLOT)
            .map(|i| {
                let now = self.sample(at + (i * SPS) as f64);
                let d = now * before.conj();
                before = now;
                d
            })
            .collect();
        // Lo que gira de más, por el error de frecuencia: primero con la secuencia, y después con toda la ranura.
        let mut extra = self.alike(at, p).1;
        let spin = |angle: f32| Complex32::from_polar(1.0, -angle);
        let rest: Complex32 = turns
            .iter()
            .map(|d| {
                let u = d * spin(extra);
                // Elevado a la cuarta, los cuatro giros posibles son el mismo.
                (u / (u.norm() + 1e-20)).powi(4) * u.norm()
            })
            .sum();
        extra += (-rest).arg() / 4.0;
        let level = turns.iter().map(|d| d.norm()).sum::<f32>() / SLOT as f32 + 1e-20;
        Slot {
            kind: p.kind,
            bits: turns
                .iter()
                .map(|d| d * spin(extra) / level)
                .flat_map(|u| [-u.im, -u.re])
                .collect(),
        }
    }

    /// La señal entre muestras, con la curva que pasa por las cuatro de alrededor.
    fn sample(&self, at: f64) -> Complex32 {
        let i = at.floor().max(1.0) as usize;
        let t = (at - i as f64) as f32;
        let Some([a, b, c, d]) = self.y.get(i - 1..i + 3).map(|w| [w[0], w[1], w[2], w[3]]) else {
            return Complex32::default();
        };
        b + (c - a) * (0.5 * t)
            + (a * 2.0 - b * 5.0 + c * 4.0 - d) * (0.5 * t * t)
            + (b * 3.0 - a - c * 3.0 + d) * (0.5 * t * t * t)
    }
}

/// Bits que se suman a los datos para que la señal no se repita; cada red usa los suyos.
pub fn scramble(mut state: u32) -> impl Iterator<Item = bool> {
    // Los lugares 32, 26, 23, 22, 16, 12, 11, 10, 8, 7, 5, 4, 2 y 1, contados desde el más nuevo.
    const TAPS: u32 = 0xDB71_0641;
    std::iter::repeat_with(move || {
        let bit = (state & TAPS).count_ones() & 1;
        state = state >> 1 | bit << 31;
        bit == 1
    })
}

/// El punto de partida del desorden para la red, y el de los bloques de sincronismo, que no la saben todavía.
pub const NO_CELL: u32 = 3;
pub fn cell_code(mcc: u16, mnc: u16, color: u8) -> u32 {
    (u32::from(mcc) << 20 | u32::from(mnc) << 6 | u32::from(color)) << 2 | 3
}

/// Saca de `soft` (bits de una ranura) un bloque, si su control está bien. Los tamaños que hay: 120, 216 y 432.
pub fn block(soft: &[f32], code: u32) -> Option<Vec<bool>> {
    let size = soft.len();
    let step = match size {
        120 => 11,
        216 => 101,
        _ => 103,
    };
    let clear: Vec<f32> = soft
        .iter()
        .zip(scramble(code))
        .map(|(v, s)| if s { -v } else { *v })
        .collect();
    // Intercalado, y después los bits del código que no se mandan: van tres de cada ocho.
    let mut mother = vec![0.0; size / 3 * 8];
    for i in 0..size {
        mother[i / 3 * 8 + [0, 1, 4][i % 3]] = clear[step * (i + 1) % size];
    }
    let mut bits = viterbi::soft(&mother, 5, &[0b10011, 0b11101, 0b10111, 0b11011]);
    bits.truncate(bits.len() - 4);
    let check = bits.iter().fold(0xFFFFu16, |c, b| {
        let c15 = c >> 15 == 1;
        c << 1 ^ if c15 != *b { 0x1021 } else { 0 }
    });
    bits.truncate(bits.len() - 16);
    (check == 0x1D0F).then_some(bits)
}

/// Los 14 bits que dicen quién usa la ranura, con los 16 que los protegen: un código de Reed-Muller.
pub fn usage_word(value: u32) -> u32 {
    const ROWS: [u32; 14] = [
        0x9B60, 0x2DE0, 0xFC20, 0xE03C, 0x983A, 0x5436, 0x2C2E, 0xFFDF, 0x8339, 0x42B5, 0x21AD,
        0x1273, 0x096B, 0x04E7,
    ];
    let check = (0..14)
        .filter(|i| value >> (13 - i) & 1 == 1)
        .fold(0, |c, i| c ^ ROWS[i]);
    value << 16 | check
}

/// Quién usa la ranura, con `words` igual a todas las [`usage_word`]. Corrige hasta 3 bits.
pub fn usage(soft: &[f32], code: u32, words: &[u32]) -> Option<u32> {
    let got = soft
        .iter()
        .zip(scramble(code))
        .fold(0, |v, (s, x)| v << 1 | u32::from((*s > 0.0) != x));
    words
        .iter()
        .position(|w| (w ^ got).count_ones() <= 3)
        .map(|v| v as u32)
}

/// El bloque de sincronismo de una ranura.
pub fn sync_block(slot: &Slot) -> Option<Vec<bool>> {
    block(&slot.bits[94..214], NO_CELL)
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// Un bloque listo para mandar: control, código, intercalado y desorden.
    pub fn encode(data: &[bool], code: u32) -> Vec<bool> {
        let mut bits = data.to_vec();
        let mut crc = 0xFFFFu16;
        for b in data {
            let c15 = crc >> 15 == 1;
            crc = crc << 1 ^ if c15 != *b { 0x1021 } else { 0 };
        }
        bits.extend((0..16).rev().map(|i| !crc >> i & 1 == 1));
        bits.extend([false; 4]);
        let size = bits.len() / 2 * 3;
        let step = [(120, 11), (216, 101), (432, 103)]
            .iter()
            .find(|s| s.0 == size)
            .expect("tamaño de bloque")
            .1;
        let mut state = 0u32;
        let mut mother = Vec::new();
        for b in bits {
            state = state << 1 | u32::from(b);
            for p in [0b10011u32, 0b11101, 0b10111, 0b11011] {
                mother.push((state & p).count_ones() & 1 == 1);
            }
        }
        let mut out = vec![false; size];
        for i in 0..size {
            out[step * (i + 1) % size] = mother[i / 3 * 8 + [0, 1, 4][i % 3]];
        }
        out.iter().zip(scramble(code)).map(|(a, b)| a ^ b).collect()
    }

    fn text(s: &[u8]) -> Vec<bool> {
        s.iter().map(|c| *c == b'1').collect()
    }

    /// Una ranura entera: `blocks` son dos medios bloques, uno entero, o el de sincronismo y medio.
    pub fn slot(kind: Kind, usage: &[bool], blocks: &[Vec<bool>]) -> Vec<bool> {
        let data = blocks.concat();
        let mut s = text(b"0001101011010110");
        s.truncate(14);
        match kind {
            Kind::Sync => {
                s.extend([true; 8]);
                s.extend([false; 64]);
                s.extend([true; 8]);
                s.extend(&data[..120]);
                s.extend(text(SYNC));
                s.extend(usage);
                s.extend(&data[120..]);
            }
            _ => {
                s.extend(&data[..216]);
                s.extend(&usage[..14]);
                s.extend(text(if kind == Kind::Full {
                    NORMAL_1
                } else {
                    NORMAL_2
                }));
                s.extend(&usage[14..]);
                s.extend(&data[216..]);
            }
        }
        s.resize(2 * SLOT, false);
        s
    }

    /// Bits → señal a [`RATE`], corrida `shift` Hz y con ruido.
    pub fn modulate(bits: &[bool], shift: f32, noise: f32) -> Vec<Complex32> {
        let taps = super::super::super::fsk::rrc(SPS as f64, 0.35);
        let mut x = vec![Complex32::default(); bits.len() / 2 * SPS + taps.len()];
        let mut phase = 0.0f32;
        for (i, b) in bits.chunks(2).enumerate() {
            phase = (phase + turn(b[0], b[1])) % std::f32::consts::TAU;
            for (k, t) in taps.iter().enumerate() {
                x[i * SPS + k] += Complex32::from_polar(t * SPS as f32, phase);
            }
        }
        let mut n = super::super::super::text::testing::noise(noise);
        for (i, s) in x.iter_mut().enumerate() {
            let turns = f64::from(shift) * i as f64 / RATE;
            *s = *s * Complex32::from_polar(1.0, (turns.fract() * std::f64::consts::TAU) as f32)
                + Complex32::new(n(), n());
        }
        x
    }
}
