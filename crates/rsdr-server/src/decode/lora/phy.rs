//! La señal de LoRa: cada símbolo es un silbido que recorre todo el ancho del canal, y lo que dice es en qué
//! frecuencia empieza. De las muestras a los bytes de cada trama.
//!
//! El formato no es público: se conoce por el trabajo de quienes lo descifraron, sobre todo J. Tapparel y otros,
//! «An Open-Source LoRa Physical Layer Prototype on GNU Radio» (<https://github.com/tapparelj/gr-lora_sdr>).

use num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::f32::consts::TAU;
use std::sync::Arc;

/// Muestras por cada paso (chip) del silbido.
const OS: usize = 2;
/// Silbidos iguales seguidos que hacen falta para reconocer un comienzo; los transmisores mandan 8 o más.
const PREAMBLE: usize = 4;
/// Silbidos que puede tener el comienzo, como mucho.
const LONGEST: usize = 80;
/// Si un símbolo dura más que esto (s), el transmisor usa menos bits en cada uno.
const LONG_SYMBOL: f64 = 0.016;

/// Corrimientos que se prueban en cada bloque (pasos).
const SHIFTS: [i32; 5] = [0, -1, 1, -2, 2];

/// Una trama con todo en orden.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub sf: u8,
    /// Ancho (Hz).
    pub bw: u32,
    /// Código de red.
    pub sync: u8,
    /// Redundancia: 1 a 4 (4/5 a 4/8).
    pub cr: u8,
    /// Traía un código de control, y coincidió.
    pub checked: bool,
    pub data: Vec<u8>,
    /// Corrimiento de la frecuencia (Hz).
    pub offset: f32,
    pub snr: f32,
}

/// La secuencia que se le suma a los datos.
fn whitening() -> impl Iterator<Item = u8> {
    std::iter::successors(Some(0xFFu8), |&s| {
        Some(s << 1 | (s >> 7 ^ s >> 5 ^ s >> 4 ^ s >> 3) & 1)
    })
}

/// CRC de los datos: los dos últimos bytes se suman al final.
fn crc(data: &[u8]) -> u16 {
    let (first, last) = data.split_at(data.len().saturating_sub(2));
    let c = first.iter().fold(0u16, |c, &b| {
        (0..8).fold(c ^ u16::from(b) << 8, |c, _| {
            if c >> 15 == 1 {
                c << 1 ^ 0x1021
            } else {
                c << 1
            }
        })
    });
    last.iter().fold(0, |v, &b| v << 8 | u16::from(b)) ^ c
}

/// Los 16 códigos de cada redundancia: cuatro bits de datos (el menos importante primero) y los de control.
fn code(nibble: u8, cr: u8) -> u8 {
    let d: [u8; 4] = std::array::from_fn(|i| nibble >> i & 1);
    let data = d[0] << 3 | d[1] << 2 | d[2] << 1 | d[3];
    if cr == 1 {
        return data << 1 | (d[0] ^ d[1] ^ d[2] ^ d[3]);
    }
    let check = (d[0] ^ d[1] ^ d[2]) << 3
        | (d[1] ^ d[2] ^ d[3]) << 2
        | (d[0] ^ d[1] ^ d[3]) << 1
        | (d[0] ^ d[2] ^ d[3]);
    (data << 4 | check) >> (4 - cr)
}

/// Suma de control del encabezado: largo, y redundancia con el aviso de CRC.
fn header_check(len: u8, flags: u8) -> u8 {
    let word = u16::from(len) << 4 | u16::from(flags & 0xF);
    // Qué bits entran en cada uno de los cinco.
    [
        0b1111_0000_0000u16,
        0b1000_1110_0001,
        0b0100_1001_1010,
        0b0010_0101_0111,
        0b0001_0010_1111,
    ]
    .iter()
    .fold(0, |v, m| v << 1 | ((word & m).count_ones() & 1) as u8)
}

/// El pico de un espectro.
#[derive(Clone, Copy, Debug, Default)]
struct Peak {
    /// En pasos, con decimales, de −N/2 a N/2.
    at: f32,
    /// Altura, y promedio de los demás (potencias).
    power: f32,
    rest: f32,
}

/// Encabezado leído.
#[derive(Clone, Copy, Debug)]
struct Header {
    len: usize,
    cr: u8,
    crc: bool,
}

struct Payload {
    /// Dónde empieza el próximo símbolo (muestras), y cuánto se corrige por símbolo.
    at: f64,
    drift: f64,
    /// Corrimiento de la frecuencia, en pasos.
    freq: f32,
    sync: u8,
    snr: f32,
    /// Bits (con su confianza) de los símbolos del bloque que se está armando, según cuánto se corrió el pico.
    block: [Vec<Vec<f32>>; 5],
    peaks: Vec<Peak>,
    nibbles: Vec<u8>,
    header: Option<Header>,
}

enum State {
    Scan,
    /// Alineado con los silbidos del comienzo: se espera el final.
    Sync {
        from: f64,
        windows: Vec<(Peak, Peak)>,
    },
    Payload(Payload),
}

pub struct Demod {
    sf: u8,
    bw: u32,
    /// Pasos de cada silbido.
    n: usize,
    /// Pocos bits por símbolo, por ser largos.
    slow: bool,
    fft: Arc<dyn Fft<f32>>,
    /// Silbido hacia arriba.
    up: Vec<Complex32>,
    buf: Vec<Complex32>,
    /// Posición de `buf[0]`.
    base: u64,
    state: State,
    /// Próxima ventana para mirar.
    scan: f64,
    /// Los últimos picos.
    last: Vec<f32>,
    /// Último espectro, y la altura en cada paso.
    work: Vec<Complex32>,
    level: Vec<f32>,
    scratch: Vec<Complex32>,
}

impl Demod {
    /// Recibe muestras a dos por paso (el doble de `bw`).
    pub fn new(sf: u8, bw: u32) -> Self {
        let n = 1usize << sf;
        let fft = FftPlanner::new().plan_fft_forward(OS * n);
        Self {
            sf,
            bw,
            n,
            slow: n as f64 / f64::from(bw) > LONG_SYMBOL,
            up: chirp(n),
            scratch: vec![Complex32::default(); fft.get_inplace_scratch_len()],
            fft,
            buf: Vec::new(),
            base: 0,
            state: State::Scan,
            scan: 0.0,
            last: Vec::new(),
            work: Vec::new(),
            level: Vec::new(),
        }
    }

    /// Largo de un símbolo (muestras).
    fn symbol(&self) -> f64 {
        (OS * self.n) as f64
    }

    /// Diferencia entre dos posiciones del espectro, que da la vuelta.
    fn wrap(&self, v: f32) -> f32 {
        let n = self.n as f32;
        (v + n / 2.0).rem_euclid(n) - n / 2.0
    }

    /// Espectro de la ventana que empieza en `at`, sin el silbido y corrido `freq` pasos. `down`: el silbido va
    /// hacia abajo.
    fn spectrum(&mut self, at: f64, freq: f32, down: bool) {
        let first = at.round().max(self.base as f64);
        // La fracción de muestra que falta es, en un silbido, un corrimiento de la frecuencia.
        let part = ((first - at) / OS as f64) as f32;
        let freq = freq + if down { -part } else { part };
        let first = first as usize - self.base as usize;
        self.work.clear();
        let size = OS * self.n;
        let turn = Complex32::from_polar(1.0, -TAU * freq / size as f32);
        let mut phase = Complex32::new(1.0, 0.0);
        for (x, up) in self.buf[first..].iter().zip(&self.up) {
            let reference = if down { *up } else { up.conj() };
            self.work.push(x * reference * phase);
            phase *= turn;
        }
        self.work.resize(size, Complex32::default());
        self.fft
            .process_with_scratch(&mut self.work, &mut self.scratch);
        // Al llegar al borde del canal el silbido sigue desde el otro, y esa parte cae todo un ancho más allá. Se
        // suman sin mirar la fase, que entre una y otra depende de la fracción de paso que falte para estar
        // alineados.
        self.level.clear();
        let (a, b) = self.work.split_at(self.n);
        self.level
            .extend(a.iter().zip(b).map(|(a, b)| a.norm() + b.norm()));
    }

    /// El pico del último espectro.
    fn peak(&self) -> Peak {
        let n = self.n;
        let (mut top, mut level, mut sum) = (0, 0.0f32, 0.0f32);
        for (i, &v) in self.level.iter().enumerate() {
            sum += v * v;
            if v > level {
                (top, level) = (i, v);
            }
        }
        // Entre dos pasos, con los de al lado, en la parte más larga.
        let size = OS * n;
        let at = if self.work[top].norm_sqr() > self.work[top + n].norm_sqr() {
            top
        } else {
            top + n
        };
        let (a, b, c) = (
            self.work[(at + size - 1) % size],
            self.work[at],
            self.work[(at + 1) % size],
        );
        let d = 2.0 * b - a - c;
        let fine = if d.norm_sqr() > 0.0 {
            ((a - c) / d).re.clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let power = level * level;
        Peak {
            at: self.wrap(top as f32 + fine),
            power,
            rest: ((sum - power) / (n - 1) as f32).max(1e-30),
        }
    }

    fn end(&self) -> f64 {
        self.base as f64 + self.buf.len() as f64
    }

    pub fn push(&mut self, iq: &[Complex32], out: &mut Vec<Frame>) {
        self.buf.extend_from_slice(iq);
        while self.advance(out) {}
        // Se guarda desde donde todavía puede hacer falta.
        let first = match &self.state {
            State::Scan => self.scan,
            State::Sync { from, windows } => from + (windows.len() as f64 - 4.0) * self.symbol(),
            State::Payload(p) => p.at,
        } - self.symbol();
        let n = (first.max(0.0) as u64).saturating_sub(self.base) as usize;
        if n > (8 * OS * self.n).max(1 << 14) {
            let n = n.min(self.buf.len());
            self.buf.drain(..n);
            self.base += n as u64;
        }
    }

    /// Un paso más, si alcanzan las muestras.
    fn advance(&mut self, out: &mut Vec<Frame>) -> bool {
        let symbol = self.symbol();
        match std::mem::replace(&mut self.state, State::Scan) {
            State::Scan => {
                if self.end() < self.scan + symbol {
                    return false;
                }
                self.spectrum(self.scan, 0.0, false);
                let p = self.peak();
                // Los silbidos del comienzo son todos iguales: el pico no se mueve.
                if self
                    .last
                    .last()
                    .is_some_and(|l| self.wrap(p.at - l).abs() > 1.0)
                {
                    self.last.clear();
                }
                self.last.push(p.at);
                self.scan += symbol;
                if self.last.len() >= PREAMBLE {
                    // Se corre la ventana hasta que el pico quede en cero.
                    let back = f64::from(p.at.rem_euclid(self.n as f32)) * OS as f64;
                    self.last.clear();
                    self.state = State::Sync {
                        from: self.scan - back,
                        windows: Vec::new(),
                    };
                }
                true
            }
            State::Sync { from, mut windows } => {
                let at = from + windows.len() as f64 * symbol;
                if self.end() < at + symbol + 1.0 {
                    self.state = State::Sync { from, windows };
                    return false;
                }
                self.spectrum(at, 0.0, false);
                let up = self.peak();
                self.spectrum(at, 0.0, true);
                let down = self.peak();
                windows.push((up, down));
                let k = windows.len();
                let falls = |w: &(Peak, Peak)| w.1.power > w.0.power;
                if k >= 4 && falls(&windows[k - 1]) && falls(&windows[k - 2]) {
                    match self.found(from, &windows) {
                        Some(p) => self.state = State::Payload(p),
                        None => self.scan = at,
                    }
                } else if k >= LONGEST || (k >= 3 && self.lost(&windows)) {
                    self.scan = at;
                } else {
                    self.state = State::Sync { from, windows };
                }
                true
            }
            State::Payload(mut p) => {
                if self.end() < p.at + symbol + 1.0 {
                    self.state = State::Payload(p);
                    return false;
                }
                match self.read(&mut p) {
                    Step::More => self.state = State::Payload(p),
                    Step::Bad => self.scan = p.at,
                    Step::Done(f) => {
                        self.scan = p.at;
                        out.push(f);
                    }
                }
                true
            }
        }
    }

    /// Ya no hay ni silbidos del comienzo ni nada que se les parezca: era ruido, u otra señal.
    fn lost(&self, windows: &[(Peak, Peak)]) -> bool {
        // Después de los iguales vienen dos distintos, y dos hacia abajo.
        windows
            .iter()
            .rev()
            .take(5)
            .filter(|(up, _)| up.at.abs() > 2.0)
            .count()
            >= 5
    }

    /// Terminó el comienzo: con un silbido hacia arriba y otro hacia abajo se separa cuánto está corrida la
    /// frecuencia de cuánto está corrido el tiempo.
    fn found(&mut self, from: f64, windows: &[(Peak, Peak)]) -> Option<Payload> {
        let k = windows.len() - 2;
        let (first, second) = (windows[k - 2].0, windows[k - 1].0);
        // Los del comienzo se van corriendo de a poco, por la diferencia entre los relojes: se sigue la recta.
        let same: Vec<(f32, &Peak)> = windows[..k - 2]
            .iter()
            .enumerate()
            .map(|(i, w)| (i as f32 - k as f32, &w.0))
            .filter(|(_, p)| p.at.abs() < 2.0)
            .collect();
        let count = same.len().max(1) as f32;
        let mean = |f: &dyn Fn(&(f32, &Peak)) -> f32| same.iter().map(f).sum::<f32>() / count;
        let (when, level) = (mean(&|s| s.0), mean(&|s| s.1.at));
        let spread = mean(&|s| (s.0 - when).powi(2));
        let slope = if same.len() >= 4 {
            let slope = mean(&|s| (s.0 - when) * (s.1.at - level)) / spread;
            // Si van y vienen no es el reloj, sino un oscilador que tiembla.
            let left = mean(&|s| (s.1.at - level - slope * (s.0 - when)).powi(2));
            if left < 0.1 {
                slope.clamp(-0.5, 0.5)
            } else {
                0.0
            }
        } else {
            0.0
        };
        let up = level - slope * when;
        let falling = if windows[k].1.power > windows[k + 1].1.power {
            windows[k].1
        } else {
            windows[k + 1].1
        };
        let (freq, late) = ((up + falling.at) / 2.0, (up - falling.at) / 2.0);
        let n = self.n as f32;
        let nibble = |p: Peak| ((p.at - up).rem_euclid(n) / 8.0).round() as u32 & 0xF;
        // Medio espectro más allá da los mismos picos, pero con las ventanas a mitad de camino entre dos símbolos:
        // ahí los del código de red se ven mucho más bajos.
        let half = n / 2.0;
        let far = if freq > 0.0 { -half } else { half };
        let symbol = self.symbol();
        let end = |late: f32| from + k as f64 * symbol - f64::from(late) * OS as f64;
        let mut seen = |freq: f32, late: f32| -> f32 {
            [1.0, 2.0]
                .map(|i| {
                    self.spectrum(end(late) - i * symbol, freq, false);
                    self.peak().power
                })
                .iter()
                .sum()
        };
        let (near, other) = (seen(freq, late), seen(freq + far, late - far));
        let (freq, late) = if other > near {
            (freq + far, late - far)
        } else {
            (freq, late)
        };
        let best = same
            .iter()
            .map(|s| s.1)
            .chain([&falling])
            .fold(falling, |a, b| if b.power > a.power { *b } else { a });
        Some(Payload {
            at: end(late) + 2.25 * symbol,
            drift: f64::from(slope) * OS as f64,
            freq,
            sync: (nibble(first) << 4 | nibble(second)) as u8,
            // El 2,1 es por lo que rinde el ruido al sumar las dos partes del espectro.
            snr: 10.0 * (2.1 * (best.power / best.rest - 1.0).max(1e-3) / n).log10(),
            block: Default::default(),
            peaks: Vec::new(),
            nibbles: Vec::new(),
            header: None,
        })
    }

    /// Lee un símbolo.
    fn read(&mut self, p: &mut Payload) -> Step {
        let reduced = p.header.is_none() || self.slow;
        let bits = usize::from(self.sf) - if reduced { 2 } else { 0 };
        self.spectrum(p.at, p.freq, false);
        p.peaks.push(self.peak());
        p.at += self.symbol() - p.drift;
        for (b, shift) in p.block.iter_mut().zip(SHIFTS) {
            b.push(self.soft_bits(bits, reduced, shift));
        }

        let length = p.header.map_or(8, |h| usize::from(h.cr) + 4);
        if p.block[0].len() < length {
            return Step::More;
        }
        // Si el oscilador se corrió de golpe, los códigos se parecen más corriendo todo el bloque.
        let cr = length as u8 - 4;
        let mut best: (Vec<u8>, f32) = Default::default();
        for block in &p.block {
            let got = decode_block(block, bits, cr);
            if got.1 > 1.05 * best.1 {
                best = got;
            }
        }
        p.block.iter_mut().for_each(Vec::clear);
        // Con los símbolos que se tendrían que haber visto se sabe cuánto se corrieron los picos.
        let errors: Vec<f32> = encode_block(&best.0, usize::from(self.sf), reduced, cr)
            .zip(p.peaks.drain(..))
            .filter(|(_, p)| p.power > 6.0 * p.rest)
            .map(|(s, p)| self.wrap(p.at - s as f32))
            .filter(|e| e.abs() < 3.0)
            .collect();
        if 2 * errors.len() > length {
            let error = f64::from(errors.iter().sum::<f32>() / errors.len() as f32) * OS as f64;
            p.drift += 0.3 * error / length as f64;
            p.at -= 0.7 * error;
        }
        p.nibbles.extend(best.0);
        if p.header.is_none() {
            let (len, flags) = (p.nibbles[0] << 4 | p.nibbles[1], p.nibbles[2]);
            let cr = flags >> 1;
            let good = header_check(len, flags) == (p.nibbles[3] & 1) << 4 | p.nibbles[4];
            if !good || p.nibbles[3] > 1 || len == 0 || !(1..=4).contains(&cr) {
                return Step::Bad;
            }
            p.header = Some(Header {
                len: usize::from(len),
                cr,
                crc: flags & 1 == 1,
            });
            p.nibbles.drain(..5);
        }
        let h = p.header.expect("ya leído");
        let total = h.len + if h.crc { 2 } else { 0 };
        if p.nibbles.len() < 2 * total {
            return Step::More;
        }
        let bytes: Vec<u8> = p.nibbles.as_chunks::<2>().0[..total]
            .iter()
            .map(|[low, high]| high << 4 | low)
            .collect();
        let data: Vec<u8> = bytes[..h.len]
            .iter()
            .zip(whitening())
            .map(|(b, w)| b ^ w)
            .collect();
        if h.crc && crc(&data) != u16::from_le_bytes([bytes[h.len], bytes[h.len + 1]]) {
            return Step::Bad;
        }
        Step::Done(Frame {
            sf: self.sf,
            bw: self.bw,
            sync: p.sync,
            cr: h.cr,
            checked: h.crc,
            data,
            offset: self.wrap(p.freq) * self.bw as f32 / self.n as f32,
            snr: p.snr,
        })
    }

    /// Los bits del último espectro, el más importante primero: cuánto más alto es el mejor pico con ese bit en
    /// uno que con ese bit en cero.
    /// `shift`: pasos que está corrido el pico.
    fn soft_bits(&self, bits: usize, reduced: bool, shift: i32) -> Vec<f32> {
        let mut best = vec![[0.0f32; 2]; bits];
        for (i, &level) in self.level.iter().enumerate() {
            let v = i as i32 - shift + if reduced { 1 } else { -1 };
            let v = v.rem_euclid(self.n as i32) as usize / if reduced { 4 } else { 1 };
            let v = v ^ v >> 1;
            for (k, b) in best.iter_mut().enumerate() {
                let b = &mut b[v >> (bits - 1 - k) & 1];
                *b = b.max(level);
            }
        }
        best.iter().map(|b| b[1] - b[0]).collect()
    }
}

enum Step {
    More,
    Bad,
    Done(Frame),
}

/// Desarma un bloque: cada símbolo trae un bit de cada código, en diagonal. Con cuánto se parecen los códigos.
fn decode_block(block: &[Vec<f32>], bits: usize, cr: u8) -> (Vec<u8>, f32) {
    let length = block.len();
    let mut words = vec![vec![0.0f32; length]; bits];
    for (i, symbol) in block.iter().enumerate() {
        for (j, &v) in symbol.iter().enumerate() {
            words[(i + 2 * bits - j - 1) % bits][i] = v;
        }
    }
    let mut total = 0.0;
    let nibbles = words.into_iter().map(|w| {
        let alike = |n: u8| -> f32 {
            let c = code(n, cr);
            w.iter()
                .enumerate()
                .map(|(i, v)| {
                    if c >> (length - 1 - i) & 1 == 1 {
                        *v
                    } else {
                        -v
                    }
                })
                .sum()
        };
        let best = (0..16u8)
            .map(|n| (n, alike(n)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let (n, level) = best.unwrap_or_default();
        total += level;
        n
    });
    (nibbles.collect(), total)
}

/// Los símbolos de un bloque: lo contrario de [`decode_block`]. `reduced`: con dos bits menos en cada uno.
fn encode_block(nibbles: &[u8], sf: usize, reduced: bool, cr: u8) -> impl Iterator<Item = usize> {
    let words: Vec<u8> = nibbles.iter().map(|&n| code(n, cr)).collect();
    let bits = words.len();
    let length = usize::from(cr) + 4;
    (0..length).map(move |i| {
        let bit = |j: usize| words[(i + 2 * bits - j - 1) % bits] >> (length - 1 - i) & 1;
        let mut v = (0..bits).fold(0usize, |v, j| v << 1 | usize::from(bit(j)));
        if reduced {
            v = v << 2 | usize::from((0..bits).fold(0, |p, j| p ^ bit(j))) << 1;
        }
        let v = (0..sf).fold(0, |g, k| g ^ v >> k);
        (v + 1) % (1 << sf)
    })
}

/// Un silbido hacia arriba.
fn chirp(n: usize) -> Vec<Complex32> {
    (0..n * OS)
        .map(|i| {
            let t = i as f64 / OS as f64;
            let turns = t * t / (2 * n) as f64 - 0.5 * t;
            Complex32::from_polar(1.0, (turns.fract() * std::f64::consts::TAU) as f32)
        })
        .collect()
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// Símbolos de una trama, como los arma un transmisor.
    pub fn symbols(sf: u8, bw: u32, cr: u8, data: &[u8]) -> Vec<usize> {
        let slow = f64::from(1u32 << sf) / f64::from(bw) > LONG_SYMBOL;
        let len = data.len() as u8;
        let flags = cr << 1 | 1;
        let check = header_check(len, flags);
        let mut nibbles = vec![len >> 4, len & 0xF, flags, check >> 4, check & 0xF];
        let bytes = data.iter().zip(whitening()).map(|(b, w)| b ^ w);
        for b in bytes.chain(crc(data).to_le_bytes()) {
            nibbles.extend([b & 0xF, b >> 4]);
        }
        let mut out = Vec::new();
        let mut at = 0;
        while at < nibbles.len() {
            let header = at == 0;
            let bits = usize::from(sf) - if header || slow { 2 } else { 0 };
            let cr = if header { 4 } else { cr };
            let block: Vec<u8> = (0..bits)
                .map(|i| nibbles.get(at + i).copied().unwrap_or(0))
                .collect();
            at += bits;
            out.extend(encode_block(&block, usize::from(sf), header || slow, cr));
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    /// La señal, a `rate` muestras por segundo, con la portadora y el reloj corridos.
    pub fn modulate(
        sf: u8,
        bw: u32,
        cr: u8,
        sync: u8,
        data: &[u8],
        rate: f64,
        offset: f64,
        ppm: f64,
    ) -> Vec<Complex32> {
        let n = f64::from(1u32 << sf);
        let list = symbols(sf, bw, cr, data);
        // (comienzo, hacia abajo, largo)
        let mut parts = vec![(0.0, false, 1.0); 10];
        parts.extend([sync >> 4, sync & 0xF].map(|s| (f64::from(s) * 8.0, false, 1.0)));
        parts.extend([(0.0, true, 1.0), (0.0, true, 1.0), (0.0, true, 0.25)]);
        parts.extend(list.iter().map(|&s| (s as f64, false, 1.0)));
        let chips = f64::from(bw) * (1.0 + ppm * 1e-6) / rate;
        let total: f64 = parts.iter().map(|p| p.2 * n).sum();
        let (mut out, mut phase, mut k, mut start) = (Vec::new(), 0.0f64, 0, 0.0);
        let mut i = 0;
        while k < parts.len() {
            let t = f64::from(i) * chips;
            if t >= start + parts[k].2 * n {
                start += parts[k].2 * n;
                k += 1;
                continue;
            }
            let (s, down, _) = parts[k];
            let f = ((s + t - start) % n) / n - 0.5;
            let f = if down { -f } else { f };
            phase += (f * f64::from(bw) + offset) / rate;
            out.push(Complex32::from_polar(
                1.0,
                (phase.fract() * std::f64::consts::TAU) as f32,
            ));
            i += 1;
        }
        assert!(f64::from(i) * chips >= total - 1.0);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cada etapa, contra los datos de gr-lora_sdr para «ABC» (SF7, 4/8 en el encabezado y 4/5 en el resto).
    #[test]
    fn stages_match_gr_lora_sdr() {
        assert_eq!(
            whitening().take(12).collect::<Vec<_>>()[8..],
            [0x0B, 0x17, 0x2F, 0x5E]
        );
        assert_eq!(
            whitening().skip(250).take(5).collect::<Vec<_>>(),
            [0x27, 0x4F, 0x9F, 0x3F, 0x7F]
        );
        for cr in 1..=4 {
            for n in 0..16u8 {
                let c = code(n, cr);
                let soft: Vec<f32> = (0..cr + 4)
                    .rev()
                    .map(|i| if c >> i & 1 == 1 { 1.0 } else { -1.0 })
                    .collect();
                let alike = |m: u8| {
                    (0..cr + 4)
                        .rev()
                        .zip(&soft)
                        .map(|(i, v)| if code(m, cr) >> i & 1 == 1 { *v } else { -v })
                        .sum::<f32>()
                };
                assert_eq!(
                    (0..16u8).max_by(|a, b| alike(*a).total_cmp(&alike(*b))),
                    Some(n)
                );
            }
        }
        let fixture: [usize; 13] = [
            0x66D, 0x349, 0xC1, 0xA1, 0x3D, 0x6F9, 0x15, 0x1BD, 0x3E, 0x7F6, 0x3FF, 0x203, 0x1FD,
        ];
        assert_eq!(testing::symbols(11, 250_000, 1, b"ABC"), fixture);
    }

    fn receive(sf: u8, bw: u32, rate: f64, iq: &[Complex32]) -> Vec<Frame> {
        let bw_hz = f64::from(bw);
        let mut channel =
            rsdr_dsp::channel::Channel::new(rate, 0.0, OS as f64 * bw_hz, 0.6 * bw_hz);
        let mut demod = Demod::new(sf, bw);
        let (mut low, mut out) = (Vec::new(), Vec::new());
        for part in iq.chunks(8192) {
            low.clear();
            channel.process(part, &mut low);
            demod.push(&low, &mut out);
        }
        out
    }

    /// Todas las velocidades y anchos, con ruido, la portadora corrida y el reloj 20 ppm rápido.
    #[test]
    fn hears_every_speed() {
        let text = b"Hola desde el cerro, 73 de LU1ABC";
        for (sf, bw) in [
            (7, 125_000),
            (8, 62_500),
            (9, 125_000),
            (10, 125_000),
            (11, 250_000),
            (12, 125_000),
        ] {
            for (cr, offset) in [(1, -0.09), (2, 0.06), (4, 0.2)] {
                let offset = offset * f64::from(bw);
                let rate = 4.1 * f64::from(bw);
                let mut iq = vec![Complex32::default(); 9_011];
                iq.extend(testing::modulate(
                    sf, bw, cr, 0x2B, text, rate, offset, 20.0,
                ));
                iq.extend(vec![Complex32::default(); 10 * (4 << sf)]);
                let mut noise = crate::decode::text::testing::noise(0.6);
                iq.iter_mut()
                    .for_each(|z| *z += Complex32::new(noise(), noise()));
                let got = receive(sf, bw, rate, &iq);
                assert_eq!(got.len(), 1, "SF{sf} {bw} {cr} {offset}");
                let f = &got[0];
                assert_eq!(
                    (f.sync, f.cr, f.checked, &f.data[..]),
                    (0x2B, cr, true, &text[..])
                );
                assert!(
                    (f64::from(f.offset) - offset).abs() < 0.02 * f64::from(bw),
                    "{} {offset}",
                    f.offset
                );
            }
        }
    }

    /// Cuántas tramas de 20 se entienden según la relación señal a ruido en el canal: `LORA_SF`, `LORA_CR`.
    #[test]
    #[ignore = "es una medición"]
    fn sensitivity() {
        let get = |k: &str| std::env::var(k).unwrap().parse::<u32>().unwrap();
        let (sf, cr) = (get("LORA_SF") as u8, get("LORA_CR") as u8);
        let bw = 125_000;
        let rate = 312_500.0;
        let limit = -2.5 * f32::from(sf) + 10.0;
        let mut noise = crate::decode::text::testing::noise(1.0);
        for up in [20.0, 10.0, 5.0, 2.5, 0.0, -2.5f32] {
            let mut good = 0;
            for i in 0..20 {
                let offset = f64::from(i - 10) * 3_000.0;
                let mut iq = vec![Complex32::default(); 3_011 + 17 * i as usize];
                iq.extend(testing::modulate(
                    sf,
                    bw,
                    cr,
                    0x12,
                    b"Hola 73 de LU1ABC",
                    rate,
                    offset,
                    f64::from(i - 10) * 2.0,
                ));
                iq.extend(vec![Complex32::default(); (1 << sf) * 10]);
                let sigma =
                    (10f32.powf(-(limit + up) / 10.0) * rate as f32 / bw as f32 / 2.0).sqrt();
                iq.iter_mut()
                    .for_each(|z| *z += Complex32::new(noise(), noise()) * sigma);
                good += receive(sf, bw, rate, &iq)
                    .iter()
                    .filter(|f| f.data == b"Hola 73 de LU1ABC")
                    .count();
            }
            println!("SF{sf} cr {cr} límite {limit} {up:+} dB: {good}/20");
        }
    }

    /// Grabaciones: `LORA_FILE` (cu8), `LORA_RATE`, `LORA_SF`, `LORA_BW`, `LORA_SHIFT`.
    #[test]
    #[ignore = "necesita grabaciones"]
    fn recordings() {
        let get = |k: &str| std::env::var(k).unwrap();
        let number = |k: &str| get(k).parse::<f64>().unwrap();
        let bytes = std::fs::read(get("LORA_FILE")).unwrap();
        let mut iq: Vec<Complex32> = if get("LORA_FILE").ends_with("cu8") {
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[i, q]| Complex32::new(f32::from(i) - 127.4, f32::from(q) - 127.4) / 128.0)
                .collect()
        } else {
            bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| {
                    Complex32::new(
                        f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                        f32::from_le_bytes([b[4], b[5], b[6], b[7]]),
                    )
                })
                .collect()
        };
        let rate = number("LORA_RATE");
        rsdr_dsp::nco::Shifter::new(rate, -number("LORA_SHIFT")).process_in_place(&mut iq);
        let got = receive(number("LORA_SF") as u8, number("LORA_BW") as u32, rate, &iq);
        for f in &got {
            let hex: String = f.data.iter().map(|b| format!("{b:02x}")).collect();
            println!(
                "sync {:02x} cr {} crc {} {:.0} Hz {:.1} dB {hex}",
                f.sync, f.cr, f.checked, f.offset, f.snr
            );
        }
        println!("{} tramas", got.len());
    }
}
