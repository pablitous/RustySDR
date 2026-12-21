//! VDL modo 2: datos entre los aviones y tierra (136,975 MHz y vecinas), en D8PSK a 10.500 símbolos
//! por segundo.
//!
//! Cada transmisión empieza con 16 símbolos conocidos: ahí se miden el momento, la frecuencia y la
//! fase. Después vienen el largo (con su corrección), y los datos en bloques Reed-Solomon (255,249)
//! intercalados. Adentro van tramas como las de X.25, separadas por `0x7E`.

use crate::channel::Channel;
use crate::fir::FirDecimator;
use num_complex::Complex32;
use std::collections::VecDeque;
use std::f32::consts::{FRAC_PI_4, TAU};

const BAUD: f64 = 10_500.0;
/// Muestras por símbolo.
const SPS: usize = 8;
/// Fase (en octavos de vuelta) de cada símbolo del comienzo.
const PREAMBLE: [i8; 16] = [0, 3, -3, 1, 1, 2, 0, 4, -3, 4, -2, 3, 1, -2, -3, 0];
const SPAN: usize = 15 * SPS;
/// Muestras a cada lado del comienzo que se miran para afinar el momento.
const SIDE: usize = 2;
/// Cuánto se tiene que parecer la señal al comienzo esperado (0 a 1).
const ALIKE: f32 = 0.75;
/// Cuánto pesa lo anterior en la referencia de fase.
const REMEMBER: f32 = 0.85;
/// Transmisiones que se siguen a la vez: si una era falsa, no tapa a la siguiente.
const MAX_BURSTS: usize = 4;
/// Largo máximo creíble, en bits: el segundo si hubo que corregir el largo.
const MAX_LEN: [usize; 2] = [0x3FFF, 0x1FFF];
/// Bloque Reed-Solomon: datos y total.
const K: usize = 249;
const N: usize = 255;

/// Una trama, con el control ya comprobado y sacado.
#[derive(Clone, Debug, PartialEq)]
pub struct Vdl2Frame {
    pub bytes: Vec<u8>,
    /// Nivel (dBFS) y error de frecuencia (Hz) de la transmisión.
    pub level: f32,
    pub drift: f32,
}

pub struct Vdl2 {
    channel: Channel,
    shape: FirDecimator,
    wide: Vec<Complex32>,
    /// Señal del canal: `buf[0]` es la muestra número `first`.
    buf: VecDeque<Complex32>,
    first: usize,
    /// Próxima muestra donde buscar un comienzo.
    next: usize,
    /// Parecido en las dos muestras anteriores, con la frecuencia y la posición.
    before: [(f32, f32); 2],
    bursts: Vec<Burst>,
    scratch: Vec<Complex32>,
}

struct Burst {
    /// Posición del próximo símbolo.
    at: f64,
    last: Complex32,
    /// Giro por símbolo que sobra, por el error de frecuencia.
    turn: f32,
    bits: Vec<bool>,
    scramble: u16,
    /// Bits que hacen falta para seguir, y el largo de los datos si ya se sabe.
    need: usize,
    length: Option<usize>,
    power: f32,
}

impl Vdl2 {
    /// Escucha el canal que está a `offset` Hz del centro.
    pub fn new(rate: f64, offset: f64) -> Self {
        Self {
            channel: Channel::new(rate, offset, BAUD * SPS as f64, 12_000.0),
            shape: FirDecimator::new(shape(), 1),
            wide: Vec::new(),
            buf: VecDeque::new(),
            first: 0,
            next: 0,
            before: [(0.0, 0.0); 2],
            bursts: Vec::new(),
            scratch: Vec::new(),
        }
    }

    pub fn process(&mut self, iq: &[Complex32], out: &mut Vec<Vdl2Frame>) {
        self.scratch.clear();
        self.wide.clear();
        self.channel.process(iq, &mut self.wide);
        self.shape.process(&self.wide, &mut self.scratch);
        self.buf.extend(&self.scratch);
        let end = self.first + self.buf.len();
        let buf = self.buf.make_contiguous();
        while self.next + SPAN + SIDE < end {
            let x = &buf[self.next - self.first..];
            let now = alike(x);
            let [older, peak] = self.before;
            if peak.0 > ALIKE && peak.0 >= older.0 && peak.0 > now.0 {
                // El momento justo, entre muestras: el vértice de una parábola. Se toman puntos
                // separados, porque cerca del máximo la diferencia es menor que el ruido.
                let at = self.next - 1 - self.first;
                let side = |at: usize| alike(&buf[at..]).0;
                let (left, right) = (side(at.saturating_sub(SIDE)), side(at + SIDE));
                let bend = left - 2.0 * peak.0 + right;
                let part = if bend < 0.0 {
                    (0.5 * (left - right) / bend).clamp(-0.5, 0.5) * SIDE as f32
                } else {
                    0.0
                };
                let at = (self.next - 1 + SPAN) as f64 + f64::from(part);
                let last = sample(buf, at - self.first as f64).unwrap_or_default();
                // Los máximos vecinos de uno mejor son la misma transmisión.
                if self.bursts.len() < MAX_BURSTS {
                    self.bursts.push(Burst::new(at + SPS as f64, last, peak.1));
                }
            }
            self.before = [peak, now];
            self.next += 1;
        }
        let first = self.first;
        self.bursts.retain_mut(|b| b.go(buf, first, out));
        let keep = self
            .bursts
            .iter()
            .map(|b| b.at as usize - 1)
            .fold(self.next.saturating_sub(1 + SIDE), usize::min);
        let drop = keep.saturating_sub(self.first).min(self.buf.len());
        self.buf.drain(..drop);
        self.first += drop;
    }
}

/// Filtro que deja pasar el menor ruido posible sin mezclar un símbolo con el siguiente.
///
/// El transmisor manda pulsos de coseno realzado (caída 0,6) ya completos, así que en las
/// frecuencias compartidas con el símbolo vecino se reparte según lo que llega de cada lado.
fn shape() -> Vec<f32> {
    const HALF: i32 = 8 * SPS as i32;
    const STEPS: i32 = 400;
    let sent = |f: f64| {
        let x = (f.abs() - 0.2) / 0.6;
        0.5 + 0.5 * (std::f64::consts::PI * x.clamp(0.0, 1.0)).cos()
    };
    // `f` en símbolos por segundo, hasta donde termina el pulso.
    let pass = |f: f64| {
        let (x, other) = (sent(f), sent(1.0 - f));
        x / (x * x + other * other)
    };
    (-HALF..=HALF)
        .map(|i| {
            let t = f64::from(i) / SPS as f64;
            let sum: f64 = (0..STEPS)
                .map(|k| {
                    let f = 0.8 * (f64::from(k) + 0.5) / f64::from(STEPS);
                    pass(f) * (std::f64::consts::TAU * f * t).cos()
                })
                .sum();
            let edge = 0.5 + 0.5 * (std::f64::consts::PI * t / 8.0).cos();
            (sum * 2.0 * 0.8 / f64::from(STEPS) / SPS as f64 * edge) as f32
        })
        .collect()
}

/// Señal en una posición fraccionaria.
fn sample(x: &[Complex32], at: f64) -> Option<Complex32> {
    let i = at as usize;
    let part = (at - i as f64) as f32;
    Some(x.get(i)? * (1.0 - part) + x.get(i + 1)? * part)
}

/// Cuánto se parece `x` a un comienzo (0 a 1), y cuánto gira de más por símbolo.
fn alike(x: &[Complex32]) -> (f32, f32) {
    let straight =
        |i: usize| x[i * SPS] * Complex32::from_polar(1.0, -FRAC_PI_4 * f32::from(PREAMBLE[i]));
    // Sin la modulación, lo que queda es un tono: su frecuencia, y después cuánto tiene de tono.
    let mut power = 0.0;
    let mut spin = Complex32::default();
    let mut before = Complex32::default();
    let clean: [Complex32; 16] = std::array::from_fn(|i| {
        let z = straight(i);
        power += z.norm_sqr();
        spin += z * before.conj();
        before = z;
        z
    });
    if spin.norm() < 0.5 * power {
        return (0.0, 0.0);
    }
    let turn = spin.arg();
    let sum: Complex32 = clean
        .iter()
        .enumerate()
        .map(|(i, z)| z * Complex32::from_polar(1.0, -turn * i as f32))
        .sum();
    (sum.norm_sqr() / (16.0 * power + 1e-20), turn)
}

impl Burst {
    fn new(at: f64, last: Complex32, turn: f32) -> Self {
        Self {
            at,
            last,
            turn,
            bits: Vec::new(),
            scramble: 0x6959,
            need: 25,
            length: None,
            power: 0.0,
        }
    }

    /// Lee lo que haya. Devuelve falso cuando terminó.
    fn go(&mut self, x: &[Complex32], first: usize, out: &mut Vec<Vdl2Frame>) -> bool {
        const GRAY: [u8; 8] = [0, 1, 3, 2, 6, 7, 5, 4];
        while let Some(z) = sample(x, self.at - first as f64) {
            let turned = (z * self.last.conj()).arg() - self.turn;
            let step = (turned / FRAC_PI_4).round();
            // Va siguiendo de a poco el error de frecuencia.
            self.turn += 0.02 * (turned - step * FRAC_PI_4);
            let code = GRAY[(step as i32).rem_euclid(8) as usize];
            // La referencia junta los símbolos anteriores: así el ruido de uno solo pesa menos.
            let moved = Complex32::from_polar(REMEMBER, self.turn + step * FRAC_PI_4);
            self.last = self.last * moved + z;
            self.at += SPS as f64;
            self.power += z.norm_sqr();
            for i in [2, 1, 0] {
                let noise = (self.scramble ^ self.scramble >> 14) & 1;
                self.scramble = self.scramble >> 1 | noise << 14;
                self.bits.push((code >> i & 1 == 1) != (noise == 1));
            }
            if self.bits.len() < self.need {
                continue;
            }
            match self.length {
                None => {
                    let Some(length) = header(&self.bits[..25]) else {
                        return false;
                    };
                    self.length = Some(length);
                    self.need = 25 + 8 * (length.div_ceil(8) + control_bytes(length.div_ceil(8)));
                }
                Some(length) => {
                    let mean = self.power / (self.bits.len() / 3) as f32;
                    let frames = data(&self.bits[25..self.need], length).unwrap_or_default();
                    out.extend(frames.into_iter().map(|bytes| Vdl2Frame {
                        bytes,
                        level: 10.0 * mean.log10(),
                        drift: self.turn / TAU * BAUD as f32,
                    }));
                    return false;
                }
            }
        }
        true
    }
}

/// Bits que entran en cada una de las 5 cuentas de control del largo.
const HEADER: [u32; 5] = [
    0b0_0000_0001_1111_1111_1111_0000,
    0b0_0111_1111_0000_1111_1110_1000,
    0b1_1000_1110_0110_0001_1110_0100,
    0b1_1011_0110_1010_0110_0110_0010,
    0b0_1101_0011_1100_1010_1010_0001,
];

/// Largo de los datos, en bits.
fn header(bits: &[bool]) -> Option<usize> {
    // Los tres primeros no se usan, y valen 0.
    let mut word = bits[3..].iter().fold(0u32, |w, &b| w << 1 | u32::from(b));
    let check = |w: u32| {
        HEADER
            .iter()
            .fold(0u32, |s, h| s << 1 | (w & h).count_ones() & 1)
    };
    let wrong = check(word);
    if wrong != 0 {
        // Un solo bit mal se corrige. Con dos, no se sabe.
        let bit = (0..22).find(|&i| check(1 << i) == wrong)?;
        word ^= 1 << bit;
    }
    // Viene con el bit menos importante primero.
    let length = ((word >> 5).reverse_bits() >> 15) as usize;
    (24..=MAX_LEN[usize::from(wrong != 0)])
        .contains(&length)
        .then_some(length)
}

/// Bytes de control del último bloque, que puede ser más corto.
fn short_control(len: usize) -> usize {
    match len {
        0..3 => 0,
        3..31 => 2,
        31..68 => 4,
        _ => 6,
    }
}

fn control_bytes(len: usize) -> usize {
    len / K * (N - K) + short_control(len % K)
}

/// Reparte los bytes en filas, de a uno por fila: así una ráfaga de errores cae en varios bloques.
fn spread(bytes: &[u8], lens: &[usize]) -> Vec<Vec<u8>> {
    let mut rows = vec![Vec::new(); lens.len()];
    let mut it = bytes.iter();
    let widest = lens.iter().copied().max().unwrap_or(0);
    for col in 0..widest {
        for (row, &len) in rows.iter_mut().zip(lens) {
            if col < len {
                row.extend(it.next());
            }
        }
    }
    rows
}

/// Corrige los datos y saca las tramas.
fn data(bits: &[bool], length: usize) -> Option<Vec<Vec<u8>>> {
    let bytes: Vec<u8> = bits
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| c.iter().rev().fold(0, |b, &x| b << 1 | u8::from(x)))
        .collect();
    let len = length.div_ceil(8);
    let blocks = len.div_ceil(K);
    let last = len - (blocks - 1) * K;
    let mut lens = vec![K; blocks];
    let mut controls = vec![N - K; blocks];
    lens[blocks - 1] = last;
    controls[blocks - 1] = short_control(last);
    let rows = spread(&bytes[..len], &lens);
    let checks = spread(&bytes[len..], &controls);
    let mut stream = Vec::with_capacity(8 * len);
    for (row, check) in rows.iter().zip(&checks) {
        let mut block = [0; N];
        block[..row.len()].copy_from_slice(row);
        block[K..K + check.len()].copy_from_slice(check);
        if !check.is_empty() {
            rs::correct(&mut block, N - K - check.len())?;
        }
        stream.extend(
            block[..row.len()]
                .iter()
                .flat_map(|b| (0..8).map(move |i| b >> i & 1 == 1)),
        );
    }
    stream.truncate(length);
    Some(frames(&stream))
}

/// Separa las tramas, saca los ceros de relleno y comprueba el control de cada una.
fn frames(bits: &[bool]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut frame: Vec<bool> = Vec::new();
    let mut ones = 0;
    for &b in bits {
        if b {
            ones += 1;
            frame.push(true);
            continue;
        }
        match ones {
            // Un cero agregado para que los datos no parezcan un separador.
            5 => {}
            6 => {
                // El separador: `0`, seis unos y `0`. Lo anterior es la trama.
                let len = frame.len().saturating_sub(7);
                if len >= 8 * 11 && len.is_multiple_of(8) {
                    let bytes: Vec<u8> = frame[..len]
                        .chunks(8)
                        .map(|c| c.iter().rev().fold(0, |b, &x| b << 1 | u8::from(x)))
                        .collect();
                    let (body, check) = bytes.split_at(bytes.len() - 2);
                    if fcs(body).to_le_bytes() == check {
                        out.push(body.to_vec());
                    }
                }
                frame.clear();
            }
            _ => frame.push(false),
        }
        ones = 0;
    }
    out
}

fn fcs(bytes: &[u8]) -> u16 {
    !bytes.iter().fold(0xFFFF, |mut r, &b| {
        r ^= u16::from(b);
        for _ in 0..8 {
            r = r >> 1 ^ if r & 1 == 1 { 0x8408 } else { 0 };
        }
        r
    })
}

/// Reed-Solomon (255,249) sobre GF(256), con el polinomio 0x187 y raíces desde α^120.
mod rs {
    use super::{K, N};

    const ROOTS: usize = N - K;
    const FIRST: usize = 120;

    const fn tables() -> ([u8; 512], [u8; 256]) {
        let (mut exp, mut log) = ([0; 512], [0; 256]);
        let mut x = 1u16;
        let mut i = 0;
        while i < 255 {
            exp[i] = x as u8;
            exp[i + 255] = x as u8;
            log[x as usize] = i as u8;
            x <<= 1;
            if x & 0x100 != 0 {
                x ^= 0x187;
            }
            i += 1;
        }
        (exp, log)
    }
    const TABLES: ([u8; 512], [u8; 256]) = tables();

    pub fn mul(a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            return 0;
        }
        TABLES.0[usize::from(TABLES.1[a as usize]) + usize::from(TABLES.1[b as usize])]
    }

    pub fn pow(e: usize) -> u8 {
        TABLES.0[e % 255]
    }

    fn inv(a: u8) -> u8 {
        pow(255 - usize::from(TABLES.1[a as usize]))
    }

    /// Valor de un polinomio, con el término independiente primero.
    fn eval(p: &[u8], x: u8) -> u8 {
        p.iter().rev().fold(0, |v, &c| mul(v, x) ^ c)
    }

    pub fn syndromes(block: &[u8; N]) -> [u8; ROOTS] {
        std::array::from_fn(|i| {
            let x = pow(FIRST + i);
            block.iter().fold(0, |v, &c| mul(v, x) ^ c)
        })
    }

    /// Corrige el bloque. Los últimos `missing` bytes no se transmitieron. `None` si no se puede.
    pub fn correct(block: &mut [u8; N], missing: usize) -> Option<usize> {
        let s = syndromes(block);
        if s == [0; ROOTS] {
            return Some(0);
        }
        // Localizador: ya incluye los lugares que faltan (Berlekamp-Massey con borraduras).
        let mut lambda = [0u8; ROOTS + 1];
        lambda[0] = 1;
        for place in 0..missing {
            let x = pow(place);
            for j in (1..=ROOTS).rev() {
                lambda[j] ^= mul(lambda[j - 1], x);
            }
        }
        let mut b = lambda;
        let mut size = missing;
        for r in missing + 1..=ROOTS {
            let d = (0..r).fold(0, |d, i| d ^ mul(lambda[i], s[r - 1 - i]));
            let mut shifted = [0; ROOTS + 1];
            shifted[1..].copy_from_slice(&b[..ROOTS]);
            if d == 0 {
                b = shifted;
                continue;
            }
            let new: [u8; ROOTS + 1] = std::array::from_fn(|i| lambda[i] ^ mul(d, shifted[i]));
            if 2 * size < r + missing {
                size = r + missing - size;
                let k = inv(d);
                b = lambda.map(|c| mul(c, k));
            } else {
                b = shifted;
            }
            lambda = new;
        }
        let degree = lambda.iter().rposition(|&c| c != 0)?;
        // Lugares donde se anula: `place` es el exponente de cada byte (0 el último).
        let places: Vec<usize> = (0..N)
            .filter(|&p| eval(&lambda, pow(255 - p % 255)) == 0)
            .collect();
        if places.len() != degree || degree == 0 {
            return None;
        }
        let omega: [u8; ROOTS] =
            std::array::from_fn(|i| (0..=i).fold(0, |v, j| v ^ mul(s[j], lambda[i - j])));
        for &p in &places {
            let x = pow(255 - p % 255);
            // Derivada: quedan los términos impares.
            let slope = (1..=ROOTS)
                .step_by(2)
                .fold(0, |v, i| v ^ mul(lambda[i], pow((255 - p % 255) * (i - 1))));
            if slope == 0 {
                return None;
            }
            // Forney, con las raíces corridas.
            let scale = pow((255 - p % 255) * (FIRST + 255 - 1));
            block[N - 1 - p] ^= mul(mul(eval(&omega, x), scale), inv(slope));
        }
        (syndromes(block) == [0; ROOTS]).then_some(places.iter().filter(|&&p| p >= missing).count())
    }

    /// Bytes de control de 249 datos.
    pub fn encode(block: &mut [u8; N]) {
        let mut g = vec![1u8];
        for i in 0..ROOTS {
            let mut next = vec![0; g.len() + 1];
            for (j, &c) in g.iter().enumerate() {
                next[j] ^= c;
                next[j + 1] ^= mul(c, pow(FIRST + i));
            }
            g = next;
        }
        let mut rest = [0u8; ROOTS];
        for &d in &block[..K] {
            let f = d ^ rest[0];
            rest.rotate_left(1);
            rest[ROOTS - 1] = 0;
            for (r, &c) in rest.iter_mut().zip(&g[1..]) {
                *r ^= mul(f, c);
            }
        }
        block[K..].copy_from_slice(&rest);
    }
}

/// Transmisiones armadas, para las pruebas.
#[doc(hidden)]
pub mod testing {
    use super::*;

    /// Señal de una transmisión con esas tramas, a `rate`.
    pub fn send(frames: &[Vec<u8>], rate: f64) -> Vec<Complex32> {
        let flag = [false, true, true, true, true, true, true, false];
        let mut bits = flag.to_vec();
        for f in frames {
            let mut ones = 0;
            for b in f.iter().chain(&fcs(f).to_le_bytes()) {
                for i in 0..8 {
                    let b = b >> i & 1 == 1;
                    bits.push(b);
                    ones = if b { ones + 1 } else { 0 };
                    if ones == 5 {
                        bits.push(false);
                        ones = 0;
                    }
                }
            }
            bits.extend(flag);
        }
        let length = bits.len();
        let mut bytes: Vec<u8> = bits
            .chunks(8)
            .map(|c| (0..8).fold(0, |b, i| b | u8::from(c.get(i) == Some(&true)) << i))
            .collect();
        let rows: Vec<(Vec<u8>, Vec<u8>)> = {
            // Se manda un byte de cada bloque por vez.
            let rows: Vec<Vec<u8>> = bytes.chunks(K).map(<[u8]>::to_vec).collect();
            bytes.clear();
            for col in 0..K {
                bytes.extend(rows.iter().filter_map(|r| r.get(col)));
            }
            rows.into_iter()
                .map(|row| {
                    let mut block = [0; N];
                    block[..row.len()].copy_from_slice(&row);
                    rs::encode(&mut block);
                    let n = if row.len() == K {
                        6
                    } else {
                        short_control(row.len())
                    };
                    (row, block[K..K + n].to_vec())
                })
                .collect()
        };
        for col in 0..N - K {
            bytes.extend(rows.iter().filter_map(|(_, c)| c.get(col)));
        }
        let mut word = (length as u32).reverse_bits() >> 15 << 5;
        for (i, h) in HEADER.iter().enumerate() {
            word |= ((word & h & !31).count_ones() & 1) << (4 - i);
        }
        let mut stream: Vec<bool> = (0..25).rev().map(|i| word >> i & 1 == 1).collect();
        stream.extend(
            bytes
                .iter()
                .flat_map(|b| (0..8).map(move |i| b >> i & 1 == 1)),
        );
        stream.resize(stream.len().next_multiple_of(3), false);
        let mut scramble = 0x6959u16;
        for b in &mut stream {
            let noise = (scramble ^ scramble >> 14) & 1;
            scramble = scramble >> 1 | noise << 14;
            *b ^= noise == 1;
        }
        const UNGRAY: [i32; 8] = [0, 1, 3, 2, 7, 6, 4, 5];
        let mut phase = 0;
        let mut symbols: Vec<i32> = vec![0; 4];
        symbols.extend(PREAMBLE.map(i32::from));
        for c in stream.chunks(3) {
            phase += UNGRAY[c.iter().fold(0, |v, &b| v << 1 | usize::from(b))];
            symbols.push(phase);
        }
        // Coseno realzado, con caída de 0,6.
        let period = rate / BAUD;
        let shape = |t: f64| {
            let a = 0.6;
            let d = 1.0 - (2.0 * a * t).powi(2);
            let sinc = if t.abs() < 1e-9 {
                1.0
            } else {
                (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t)
            };
            if d.abs() < 1e-6 {
                return sinc * std::f64::consts::FRAC_PI_4;
            }
            sinc * (std::f64::consts::PI * a * t).cos() / d
        };
        (0..((symbols.len() + 8) as f64 * period) as usize)
            .map(|i| {
                let t = i as f64 / period - 4.0;
                let near = (t.floor() as i64 - 5).max(0)..(t.floor() as i64 + 7).max(0);
                near.filter_map(|k| {
                    let p = *symbols.get(k as usize)?;
                    Some(
                        Complex32::from_polar(1.0, FRAC_PI_4 * (p % 8) as f32)
                            * shape(t - k as f64) as f32,
                    )
                })
                .sum()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random(seed: &mut u64) -> f32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 40) as f32 / (1 << 24) as f32
    }

    /// Ruido de esa potencia.
    fn noise(n: usize, power: f32, seed: &mut u64) -> Vec<Complex32> {
        (0..n)
            .map(|_| {
                let r = (-power * (1.0 - random(seed)).ln()).sqrt();
                Complex32::from_polar(r, TAU * random(seed))
            })
            .collect()
    }

    fn body(len: usize, seed: &mut u64) -> Vec<u8> {
        (0..len).map(|_| (256.0 * random(seed)) as u8).collect()
    }

    #[test]
    fn block_correction() {
        let mut seed = 5;
        for missing in [0, 2, 4] {
            let mut block = [0; N];
            block[..60].copy_from_slice(&body(60, &mut seed));
            rs::encode(&mut block);
            assert_eq!(rs::syndromes(&block), [0; 6]);
            let good = block;
            for _ in 0..200 {
                let mut b = good;
                b[N - missing..].fill(0);
                let errors = (6 - missing) / 2;
                for _ in 0..errors {
                    b[(60.0 * random(&mut seed)) as usize] = (256.0 * random(&mut seed)) as u8;
                }
                assert!(rs::correct(&mut b, missing).unwrap() <= errors);
                assert_eq!(b, good);
            }
        }
    }

    /// Tramas de varios largos, corridas en frecuencia y con ruido.
    #[test]
    fn reads_bursts() {
        let mut seed = 77;
        for (rate, offset, drift) in [
            (1_024_000.0, 100_000.0, 400.0),
            (2_400_000.0, -325_000.0, -700.0),
        ] {
            let mut v = Vdl2::new(rate, offset);
            for lens in [
                vec![12],
                vec![40],
                vec![90, 25],
                vec![300],
                vec![240, 500, 13],
            ] {
                let frames: Vec<Vec<u8>> = lens.iter().map(|&n| body(n, &mut seed)).collect();
                // 20 dB sobre el ruido, en el ancho del canal.
                let level = 0.1f32;
                let power = level * level * 10f32.powf(-2.0) * (rate / BAUD) as f32;
                let signal = testing::send(&frames, rate);
                let mut x = noise(signal.len() + 40_000, power, &mut seed);
                let mut s = vec![Complex32::default(); x.len()];
                s[11_111..11_111 + signal.len()].copy_from_slice(&signal);
                crate::nco::Shifter::new(rate, offset + drift).process_in_place(&mut s);
                x.iter_mut().zip(&s).for_each(|(x, s)| *x += s * level);
                let mut out = Vec::new();
                x.chunks(8_192).for_each(|c| v.process(c, &mut out));
                let got: Vec<_> = out.iter().map(|f| f.bytes.clone()).collect();
                assert_eq!(got, frames, "{lens:?}");
                assert!((out[0].drift - drift as f32).abs() < 30.0);
                assert!((out[0].level + 20.0).abs() < 3.0, "{}", out[0].level);
            }
        }
    }

    /// Con cuánto ruido se sigue leyendo.
    #[test]
    #[ignore = "mide, no comprueba"]
    fn sensitivity() {
        let mut seed = 9;
        let rate = 210_000.0;
        for db in [13.0, 14.0, 15.0, 16.0, 18.0] {
            let mut good = 0;
            for i in 0..60 {
                let frames = vec![body(150, &mut seed)];
                let signal = testing::send(&frames, rate);
                let power = 10f32.powf(-db / 10.0) * (rate / BAUD) as f32;
                let mut x = noise(signal.len() + 8_000, power, &mut seed);
                let mut s = signal.clone();
                crate::nco::Shifter::new(rate, 20.0 * f64::from(i) - 600.0)
                    .process_in_place(&mut s);
                x[3_000..].iter_mut().zip(&s).for_each(|(x, s)| *x += s);
                let mut out = Vec::new();
                Vdl2::new(rate, 0.0).process(&x, &mut out);
                good += out.len();
            }
            println!("{db} dB: {good}/60");
        }
    }

    #[test]
    fn noise_invents_nothing() {
        let mut seed = 3;
        let mut v = Vdl2::new(210_000.0, 0.0);
        let mut out = Vec::new();
        for _ in 0..200 {
            v.process(&noise(21_000, 0.01, &mut seed), &mut out);
            assert!(v.buf.len() < 100_000);
        }
        assert_eq!(out, []);
    }

    /// `VDL2_FILE`: WAV de 16 bits en I/Q, y `VDL2_RATE` su tasa verdadera.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let raw = std::fs::read(std::env::var("VDL2_FILE").unwrap()).unwrap();
        let rate: f64 = std::env::var("VDL2_RATE").unwrap().parse().unwrap();
        let part = |a: u8, b: u8| f32::from(i16::from_le_bytes([a, b])) / 32_768.0;
        let iq: Vec<Complex32> = raw[44..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| Complex32::new(part(c[0], c[1]), part(c[2], c[3])))
            .collect();
        let mut v = Vdl2::new(rate, 0.0);
        let mut out = Vec::new();
        iq.chunks(10_000).for_each(|c| v.process(c, &mut out));
        for f in &out {
            println!("{:.1} dB {:.0} Hz {:02x?}", f.level, f.drift, f.bytes);
            println!(
                "{}",
                f.bytes
                    .iter()
                    .map(|b| (b & 0x7F) as char)
                    .filter(|c| !c.is_control())
                    .collect::<String>()
            );
        }
    }
}
