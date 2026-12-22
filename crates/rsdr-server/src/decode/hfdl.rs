//! HFDL (ARINC 635): los mensajes de los aviones en onda corta, sobre todo cruzando océanos.
//!
//! Es una portadora en 1440 Hz (en USB) modulada en fase a 1800 símbolos por segundo, con 2, 4 u 8
//! fases. Cada transmisión empieza con dos secuencias iguales de 127 símbolos, sigue otra que dice
//! la velocidad, y después alterna 30 símbolos de datos con 15 conocidos. Como el eco de la onda
//! corta deforma la señal, para cada tramo de datos se calcula el ecualizador que mejor devuelve los
//! símbolos conocidos de alrededor. Los números del formato son los de dumphfdl.

use super::afsk::crc16;
use super::fec::viterbi_soft;
use super::wsjt::{self, now_ms};
use super::{Context, Decoder, DigitalMode, vdl2};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::protocol::Decoded;
use rsdr_dsp::resample::IqResampler;
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use tokio::sync::mpsc;

const CARRIER: f32 = 1440.0;
const BAUD: usize = 1800;
/// Muestras por símbolo con las que se trabaja.
const SPS: usize = 4;
const RATE: usize = BAUD * SPS;
/// Medio largo (en símbolos) y caída del filtro de recepción.
const RRC_HALF: usize = 5;
const ROLLOFF: f32 = 0.31;

/// Las secuencias conocidas: el comienzo (dos veces), la velocidad (con una repetición de 15) y las
/// nueve de entrenamiento.
const START: usize = 127;
const SPEED: usize = 127 + 15;
const TRAIN: usize = 15;
const HEADER: usize = 2 * START + SPEED + 9 * TRAIN;
const DATA: usize = 30;
const FRAME: usize = DATA + TRAIN;

/// Símbolos que se suman en fase al buscar el comienzo: pocos, para tolerar mala sintonía.
const PIECE: usize = 8;
/// Parecido (de 0 a 1) para creer que es un comienzo; el ruido da 0,31.
const LIKE: f32 = 0.44;
/// Coeficientes del ecualizador, a medio símbolo entre sí.
const TAPS: usize = 17;
/// Alcance de los símbolos conocidos que se usan para cada tramo.
const REACH: usize = 120;

/// Código convolucional de largo 7.
const POLYS: [u32; 2] = [0x6D, 0x4F];
const ROWS: usize = 40;

#[derive(Clone, Copy)]
struct Speed {
    /// Desde dónde empieza la secuencia que la identifica.
    shift: usize,
    bits_per_symbol: usize,
    frames: usize,
    /// Cada bit va dos veces.
    doubled: bool,
    column_shift: usize,
}

const fn speed(shift: usize, bits_per_symbol: usize, doubled: bool, long: bool) -> Speed {
    Speed {
        shift,
        bits_per_symbol,
        doubled,
        frames: if long { 168 } else { 72 },
        column_shift: if long { 23 } else { 17 },
    }
}

/// 300, 600, 1200 y 1800 bits por segundo, en un turno y en dos.
const SPEEDS: [Speed; 8] = [
    speed(72, 1, true, false),
    speed(82, 1, false, false),
    speed(113, 2, false, false),
    speed(123, 3, false, false),
    speed(61, 1, true, true),
    speed(103, 1, false, true),
    speed(93, 2, false, true),
    speed(9, 3, false, true),
];

const START_BITS: u128 = 0x5BBC_7457_03D9_8939_F208_D536_942C_32FE;
const SPEED_BITS: &[u8; 127] = b"0111011011110100010110010111110001000000110011011000111001110101110000100110000010101011010010010100111001000110101000011111110";
const TRAIN_BITS: u16 = 0x9AF;

/// Un bit en 0 es fase 0, y en 1, fase opuesta.
fn sign(bit: bool) -> f32 {
    if bit { -1.0 } else { 1.0 }
}

fn start_symbol(i: usize) -> f32 {
    sign(START_BITS >> (127 - i) & 1 == 1)
}

fn speed_symbol(speed: &Speed, i: usize) -> f32 {
    sign(SPEED_BITS[(speed.shift + i) % 127] == b'1')
}

fn train_symbol(i: usize) -> f32 {
    sign(TRAIN_BITS >> (14 - i) & 1 == 1)
}

/// El símbolo de cada lugar de la transmisión, o `None` donde van datos.
fn known(speed: &Speed, i: usize) -> Option<f32> {
    match i {
        _ if i < 2 * START => Some(start_symbol(i % START)),
        _ if i < 2 * START + SPEED => Some(speed_symbol(speed, i - 2 * START)),
        _ if i < HEADER => Some(train_symbol((i - 2 * START - SPEED) % TRAIN)),
        _ => ((i - HEADER) % FRAME).checked_sub(DATA).map(train_symbol),
    }
}

/// La secuencia que mezcla los datos: se repite cada 120 símbolos.
fn scrambler() -> impl Iterator<Item = bool> {
    let mut state = 0u16;
    (0..).map(move |i| {
        if i % 120 == 0 {
            state = 0x4D4B;
        }
        let b = (state & 0x4001).count_ones() & 1 == 1;
        state = (state << 1 | u16::from(b)) & 0x7FFF;
        b
    })
}

/// Para cada bit codificado, en qué lugar de la transmisión viaja.
fn interleaving(speed: &Speed) -> Vec<usize> {
    let count = speed.frames * DATA * speed.bits_per_symbol;
    let columns = count / ROWS;
    let mut place = vec![0; count];
    let (mut row, mut col) = (0, 0);
    for n in 0..count {
        place[row * columns + col] = n;
        row += 1;
        if row == ROWS {
            row = 0;
            col += 1;
        }
        col = (col + columns - speed.column_shift) % columns;
    }
    let (mut row, mut col) = (0, 0);
    (0..count)
        .map(|_| {
            let n = place[row * columns + col];
            row = (row + 9) % ROWS;
            col += usize::from(row == 0);
            n
        })
        .collect()
}

/// Filtro de raíz de coseno alzado, a `SPS` muestras por símbolo.
fn rrc() -> Vec<f32> {
    let half = (RRC_HALF * SPS) as i32;
    let a = ROLLOFF;
    let mut h: Vec<f32> = (-half..=half)
        .map(|i| {
            let t = i as f32 / SPS as f32;
            if i == 0 {
                1.0 - a + 4.0 * a / PI
            } else {
                ((PI * t * (1.0 - a)).sin() + 4.0 * a * t * (PI * t * (1.0 + a)).cos())
                    / (PI * t * (1.0 - (4.0 * a * t).powi(2)))
            }
        })
        .collect();
    let sum: f32 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= sum);
    h
}

/// Resuelve `a·x = b`, con `a` hermítica y definida positiva (Cholesky).
#[allow(clippy::needless_range_loop)] // Así se lee como la cuenta.
fn solve(a: &mut [[Complex32; TAPS]; TAPS], b: &mut [Complex32; TAPS]) {
    for j in 0..TAPS {
        for k in 0..j {
            let v = a[j][k];
            for i in j..TAPS {
                let s = a[i][k] * v.conj();
                a[i][j] -= s;
            }
        }
        let d = a[j][j].re.max(1e-20).sqrt();
        (j..TAPS).for_each(|i| a[i][j] /= d);
    }
    for i in 0..TAPS {
        for k in 0..i {
            let s = a[i][k] * b[k];
            b[i] -= s;
        }
        b[i] /= a[i][i].re;
    }
    for i in (0..TAPS).rev() {
        for k in i + 1..TAPS {
            let s = a[k][i].conj() * b[k];
            b[i] -= s;
        }
        b[i] /= a[i][i].re;
    }
}

/// Un paquete comprobado (o no: eso se ve al leerlo), con el desvío de frecuencia que traía.
#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub bytes: Vec<u8>,
    pub offset_hz: f32,
    pub bits_per_second: u32,
}

/// Audio de 12 kHz a paquetes.
pub struct Hfdl {
    phase: f32,
    step: f32,
    resampler: IqResampler,
    filter: Vec<f32>,
    /// Antes y después del filtro.
    raw: Vec<Complex32>,
    x: Vec<Complex32>,
    /// La próxima muestra en la que buscar un comienzo.
    pos: usize,
    /// El mejor comienzo que se vio, su parecido, y dónde: se confirma medio símbolo después.
    best: Option<(f32, usize)>,
    /// Comienzo confirmado: falta que llegue el resto.
    frame: Option<(usize, f32, Speed)>,
}

impl Hfdl {
    pub fn new(rate: u32) -> Self {
        let filter = rrc();
        Self {
            phase: 0.0,
            step: TAU * CARRIER / rate as f32,
            resampler: IqResampler::new(u64::from(rate), RATE as u64),
            raw: vec![Complex32::default(); filter.len() - 1],
            filter,
            x: Vec::new(),
            pos: 0,
            best: None,
            frame: None,
        }
    }

    pub fn process(&mut self, audio: &[f32], out: &mut Vec<Packet>) {
        let shifted: Vec<Complex32> = audio
            .iter()
            .map(|&a| {
                self.phase = (self.phase + self.step) % TAU;
                Complex32::from_polar(a, -self.phase)
            })
            .collect();
        self.resampler.process(&shifted, &mut self.raw);
        let n = self.filter.len();
        for w in self.raw.windows(n) {
            self.x
                .push(w.iter().zip(&self.filter).map(|(z, h)| z * h).sum());
        }
        self.raw.drain(..self.raw.len() + 1 - n);
        self.advance(out);
    }

    fn advance(&mut self, out: &mut Vec<Packet>) {
        // Lugar para los coeficientes del ecualizador a cada lado.
        const MARGIN: usize = TAPS + 1;
        loop {
            if let Some((start, offset, speed)) = &self.frame {
                let len = (HEADER + speed.frames * FRAME) * SPS + MARGIN;
                if self.x.len() < start + len {
                    return;
                }
                let samples = &self.x[start - MARGIN..start + len];
                out.push(read_frame(samples, MARGIN, *offset, speed));
                self.pos = start + len - MARGIN;
                self.frame = None;
            }
            // Hasta la secuencia de velocidad.
            let need = (2 * START + SPEED) * SPS + 2 * SPS;
            while self.frame.is_none() {
                if self.x.len() < self.pos + need {
                    let drop = self.pos.saturating_sub(MARGIN + SPS);
                    self.x.drain(..drop);
                    self.pos -= drop;
                    if let Some((_, at)) = &mut self.best {
                        *at -= drop;
                    }
                    return;
                }
                let like = self.likeness(self.pos);
                match self.best {
                    Some((best, at)) if like <= best => {
                        if self.pos >= at + SPS / 2 {
                            self.best = None;
                            self.frame = self.confirm(at);
                        }
                    }
                    _ if like > LIKE && self.pos >= MARGIN => self.best = Some((like, self.pos)),
                    _ => {}
                }
                self.pos += 1;
            }
        }
    }

    /// Cuánto se parece a las dos secuencias del comienzo.
    fn likeness(&self, at: usize) -> f32 {
        let mut sum = 0.0;
        let mut energy = 0.0;
        for first in (0..2 * START).step_by(PIECE) {
            let mut z = Complex32::default();
            for i in first..(first + PIECE).min(2 * START) {
                let v = self.x[at + i * SPS];
                z += v * start_symbol(i % START);
                energy += v.norm_sqr();
            }
            sum += z.norm();
        }
        sum / (2.0 * START as f32 * energy + 1e-20).sqrt()
    }

    /// Mide el desvío de frecuencia y busca qué velocidad anuncia.
    fn confirm(&self, at: usize) -> Option<(usize, f32, Speed)> {
        let symbol = |i: usize| self.x[at + i * SPS];
        let pieces: Vec<Complex32> = (0..2 * START / PIECE)
            .map(|p| {
                (p * PIECE..(p + 1) * PIECE)
                    .map(|i| symbol(i) * start_symbol(i % START))
                    .sum()
            })
            .collect();
        // Con tramos cada vez más separados, sin perder la cuenta de las vueltas.
        let mut turn = 0.0f32;
        for lag in [1usize, 3, 9] {
            let z: Complex32 = (lag..pieces.len())
                .map(|k| pieces[k] * pieces[k - lag].conj())
                .sum();
            let lag = (lag * PIECE) as f32;
            let expected = turn * lag;
            let error = (z * Complex32::from_polar(1.0, -expected)).arg();
            turn += error / lag;
        }
        let first = 2 * START;
        let energy: f32 = (first..first + SPEED).map(|i| symbol(i).norm_sqr()).sum();
        let score = |s: &Speed| -> f32 {
            let total: f32 = (0..SPEED)
                .step_by(18)
                .map(|p| {
                    (p..(p + 18).min(SPEED))
                        .map(|i| {
                            let turned = Complex32::from_polar(1.0, -turn * (first + i) as f32);
                            symbol(first + i) * turned * speed_symbol(s, i)
                        })
                        .sum::<Complex32>()
                        .norm()
                })
                .sum();
            total / (SPEED as f32 * energy + 1e-20).sqrt()
        };
        let (best, speed) = SPEEDS
            .iter()
            .map(|s| (score(s), *s))
            .max_by(|a, b| a.0.total_cmp(&b.0))?;
        (best > 0.4).then_some((at, turn, speed))
    }
}

/// Decodifica una transmisión completa. `at`: la muestra de su primer símbolo; `turn`: lo que gira la
/// portadora por símbolo.
fn read_frame(x: &[Complex32], at: usize, turn: f32, speed: &Speed) -> Packet {
    let x: Vec<Complex32> = x
        .iter()
        .enumerate()
        .map(|(i, z)| z * Complex32::from_polar(1.0, -turn * (i as f32 - at as f32) / SPS as f32))
        .collect();
    let total = HEADER + speed.frames * FRAME;
    let window = |symbol: usize| -> [Complex32; TAPS] {
        let first = at + symbol * SPS - (TAPS - 1);
        std::array::from_fn(|m| x[first + 2 * m])
    };
    let points = 1usize << speed.bits_per_symbol;
    let mut soft = Vec::with_capacity(speed.frames * DATA * speed.bits_per_symbol);
    let mut flips = scrambler();
    for f in 0..speed.frames {
        let first = HEADER + f * FRAME;
        let middle = first + DATA / 2;
        let mut a = [[Complex32::default(); TAPS]; TAPS];
        let mut b = [Complex32::default(); TAPS];
        let near: Vec<(f32, f32, [Complex32; TAPS])> = (middle.saturating_sub(REACH)
            ..(middle + REACH).min(total))
            .filter_map(|i| {
                let weight = (-(i.abs_diff(middle) as f32) / 50.0).exp();
                Some((weight, known(speed, i)?, window(i)))
            })
            .collect();
        for (weight, value, w) in &near {
            for i in 0..TAPS {
                let v = w[i].conj() * *weight;
                (0..=i).for_each(|k| a[i][k] += v * w[k]);
                b[i] += v * *value;
            }
        }
        let trace: f32 = (0..TAPS).map(|i| a[i][i].re).sum();
        (0..TAPS).for_each(|i| a[i][i] += trace / TAPS as f32 * 0.02 + 1e-12);
        solve(&mut a, &mut b);
        let apply =
            |w: &[Complex32; TAPS]| -> Complex32 { w.iter().zip(&b).map(|(x, c)| x * c).sum() };
        let (mut error, mut weights) = (0.0, 0.0);
        for (weight, value, w) in &near {
            error += weight * (apply(w) - value).norm_sqr();
            weights += weight;
        }
        let noise = (error / weights).max(1e-3);
        for i in 0..DATA {
            let z = apply(&window(first + i)) * sign(flips.next().unwrap_or_default());
            // La distancia al punto más cercano con cada valor de cada bit.
            for bit in (0..speed.bits_per_symbol).rev() {
                let mut nearest = [f32::MAX; 2];
                for p in 0..points {
                    let point = Complex32::from_polar(1.0, TAU * p as f32 / points as f32);
                    let label = p ^ p >> 1;
                    let d = (z - point).norm_sqr();
                    let n = &mut nearest[label >> bit & 1];
                    *n = n.min(d);
                }
                soft.push((nearest[0] - nearest[1]) / noise);
            }
        }
    }
    let mut coded: Vec<f32> = interleaving(speed).into_iter().map(|n| soft[n]).collect();
    if speed.doubled {
        coded = coded
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| c[0] + c[1])
            .collect();
    }
    let bits = viterbi_soft(&coded, 7, &POLYS);
    let per_second = BAUD * speed.bits_per_symbol / if speed.doubled { 4 } else { 2 };
    Packet {
        bytes: bits
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| (0..8).fold(0, |v, i| v | u8::from(c[i]) << i))
            .collect(),
        offset_hz: turn * BAUD as f32 / TAU,
        bits_per_second: (per_second * DATA / FRAME) as u32,
    }
}

/// Estaciones de tierra.
const GROUND: [(u8, &str); 16] = [
    (1, "San Francisco"),
    (2, "Molokai"),
    (3, "Reykjavik"),
    (4, "Riverhead"),
    (5, "Auckland"),
    (6, "Hat Yai"),
    (7, "Shannon"),
    (8, "Johannesburg"),
    (9, "Barrow"),
    (10, "Muan"),
    (11, "Albrook"),
    (13, "Santa Cruz"),
    (14, "Krasnoyarsk"),
    (15, "Al Muharraq"),
    (16, "Agana"),
    (17, "Canarias"),
];

fn ground(id: u8) -> String {
    let id = id & 0x7F;
    GROUND
        .iter()
        .find(|g| g.0 == id)
        .map_or_else(|| format!("#{id}"), |g| g.1.into())
}

/// Si los dos bytes que siguen a los primeros `len` son su control.
fn checked(b: &[u8], len: usize) -> bool {
    matches!(b.get(len..len + 2), Some(&[lo, hi]) if crc16(&b[..len]) == u16::from_le_bytes([lo, hi]))
}

/// Lee los paquetes. Recuerda la dirección de los aviones: en cada mensaje va un número corto.
#[derive(Default)]
pub struct Reader {
    planes: HashMap<u8, String>,
}

impl Reader {
    pub fn read(&mut self, p: &Packet, freq: u64, now: i64) -> Vec<Decoded> {
        let b = &p.bytes;
        let mut out = Vec::new();
        if b[0] & 1 == 0 {
            // Aviso periódico de una estación de tierra.
            if checked(b, 64) {
                let station = ground(b[1]);
                out.push(notice("SPDU", false, &station, None, String::new()));
            }
        } else if b[0] & 2 != 0 {
            let count = usize::from(b[0] >> 2 & 0xF);
            let header = 6 + count;
            if checked(b, header) {
                let (plane, station) = (b[2], ground(b[1]));
                self.units(
                    &b[6..header],
                    &b[header + 2..],
                    plane,
                    &station,
                    true,
                    &mut out,
                );
            }
        } else {
            let aircraft = usize::from(b[0] >> 4 & 7) + 1;
            let mut header = 2;
            let mut lists = Vec::new();
            for _ in 0..aircraft {
                let Some(&[plane, count]) = b.get(header..header + 2) else {
                    return out;
                };
                let first = header + 2;
                header = first + usize::from(count >> 4);
                lists.push((plane, first..header));
            }
            if checked(b, header) {
                let station = ground(b[1]);
                let mut rest = &b[header + 2..];
                for (plane, sizes) in lists {
                    let used = self.units(&b[sizes], rest, plane, &station, false, &mut out);
                    rest = &rest[used..];
                }
            }
        }
        for d in &mut out {
            (d.freq, d.time) = (freq, now);
        }
        out
    }

    /// Las unidades para (o de) un avión. Devuelve cuántos bytes ocupan.
    fn units(
        &mut self,
        sizes: &[u8],
        data: &[u8],
        plane: u8,
        station: &str,
        downlink: bool,
        out: &mut Vec<Decoded>,
    ) -> usize {
        let mut at = 0;
        for &size in sizes {
            let len = usize::from(size) + 1;
            let Some(unit) = data.get(at..at + len) else {
                return data.len();
            };
            at += len;
            if len >= 3 && checked(unit, len - 2) {
                out.extend(self.unit(&unit[..len - 2], plane, station, downlink));
            }
        }
        at
    }

    fn unit(&mut self, b: &[u8], plane: u8, station: &str, downlink: bool) -> Option<Decoded> {
        // La dirección del avión va con los bits de cada byte al revés.
        let icao = || {
            let a = b.get(1..4)?;
            Some(
                a.iter()
                    .map(|v| format!("{:02X}", v.reverse_bits()))
                    .collect::<String>(),
            )
        };
        let (word, rest) = match b[0] {
            0x0D | 0x1D => (None, &b[1..]),
            0x8F | 0xBF | 0x4F => (Some("LOGON"), b.get(4..)?),
            0x9F | 0x5F => {
                self.planes.insert(*b.get(4)?, icao()?);
                (Some("LOGON OK"), b.get(8..).unwrap_or_default())
            }
            0x2F => (Some("LOGON DENIED"), b.get(5..)?),
            0x3F => (Some("LOGOFF"), b.get(5..)?),
            _ => return None,
        };
        let address = if word.is_some() {
            Some(icao()?)
        } else {
            self.planes.get(&plane).cloned()
        };
        if word == Some("LOGOFF") {
            self.planes.retain(|_, a| Some(&*a) != address.as_ref());
        }
        let mut d = match rest {
            [0xFF, 0xFF, 0x01, block @ ..] => vdl2::acars(block, DigitalMode::Hfdl, 0, 0)?,
            // Rendimiento y frecuencias: traen el vuelo, la posición y la hora.
            [0xFF, 0xD1 | 0xD5, data @ ..] if data.len() >= 13 => {
                let flight: String = data[..6]
                    .iter()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .map(|&c| c as char)
                    .collect();
                let raw =
                    u64::from_le_bytes([data[6], data[7], data[8], data[9], data[10], 0, 0, 0]);
                // Enteros de 20 bits con signo: 180 grados es el mayor.
                let signed =
                    |v: u64| f64::from((v as i32) << 12 >> 12) * 180.0 / f64::from(0x7FFFF);
                let (lat, lon) = (signed(raw), signed(raw >> 20));
                let seconds = 2 * u32::from(u16::from_le_bytes([data[11], data[12]]));
                let time = format!(
                    "{:02}:{:02}:{:02} UTC",
                    seconds / 3600,
                    seconds / 60 % 60,
                    seconds % 60
                );
                let mut d = notice("POS", downlink, station, address.clone(), time);
                if lat.abs() <= 90.0 && lon.abs() <= 180.0 && (lat, lon) != (0.0, 0.0) {
                    (d.lat, d.lon) = (Some(lat), Some(lon));
                }
                if !flight.is_empty() {
                    d.callsign.get_or_insert(flight.clone());
                    set(&mut d, "flight", flight.into());
                }
                d
            }
            _ => notice("LINK", downlink, station, address.clone(), word?.into()),
        };
        set(&mut d, "downlink", downlink.into());
        set(&mut d, "ground", station.into());
        if let Some(w) = word.filter(|w| !d.msg.starts_with(w)) {
            d.msg = format!("{w} {}", d.msg).trim().into();
        }
        if let Some(a) = address {
            set(&mut d, "icao", a.clone().into());
            d.callsign.get_or_insert(a);
        }
        Some(d)
    }
}

fn set(d: &mut Decoded, key: &str, value: serde_json::Value) {
    if let Some(a) = d.acars.as_mut().and_then(|a| a.as_object_mut()) {
        a.insert(key.into(), value);
    }
}

fn notice(
    label: &str,
    downlink: bool,
    station: &str,
    callsign: Option<String>,
    msg: String,
) -> Decoded {
    Decoded {
        mode: DigitalMode::Hfdl.name().into(),
        callsign: callsign.or_else(|| (label == "SPDU").then(|| station.into())),
        msg,
        acars: Some(serde_json::json!({
            "label": label,
            "downlink": downlink,
            "ground": station,
        })),
        ..Default::default()
    }
}

pub struct HfdlDecoder {
    demod: Hfdl,
    reader: Reader,
    tx: mpsc::Sender<DspOutput>,
}

impl HfdlDecoder {
    pub fn new(ctx: &Context) -> Self {
        Self {
            demod: Hfdl::new(wsjt::RATE),
            reader: Reader::default(),
            tx: ctx.tx.clone(),
        }
    }
}

impl Decoder for HfdlDecoder {
    fn audio(&mut self, pcm: &[i16], dial: u64) {
        let audio: Vec<f32> = pcm.iter().map(|&s| f32::from(s) / 32_768.0).collect();
        let mut packets = Vec::new();
        self.demod.process(&audio, &mut packets);
        for p in packets {
            for d in self.reader.read(&p, dial, now_ms()) {
                let _ = self.tx.try_send(DspOutput::Decoded(Box::new(d)));
            }
        }
    }

    fn retune(&mut self) {
        self.demod = Hfdl::new(wsjt::RATE);
        // Los números de los aviones son de cada frecuencia.
        self.reader = Reader::default();
    }
}

#[cfg(test)]
mod tests {
    use super::super::text::testing::noise;
    use super::*;

    /// Modula un paquete. `echo`: retraso (en símbolos) y nivel de una copia de la señal.
    fn send(bytes: &[u8], speed: &Speed, offset: f32, echo: (f32, f32)) -> Vec<f32> {
        let count = speed.frames * DATA * speed.bits_per_symbol;
        let bits = count / if speed.doubled { 4 } else { 2 };
        let bytes = [bytes, &vec![0; bits / 8 + 1 - bytes.len()]].concat();
        let mut state = 0u32;
        let mut coded = Vec::new();
        for i in 0..bits {
            state = state << 1 | u32::from(bytes[i / 8] >> (i % 8) & 1);
            for p in POLYS {
                let b = (state & p).count_ones() & 1 == 1;
                coded.extend(vec![b; if speed.doubled { 2 } else { 1 }]);
            }
        }
        let mut sent = vec![false; count];
        for (b, n) in coded.iter().zip(interleaving(speed)) {
            sent[n] = *b;
        }
        let points = 1 << speed.bits_per_symbol;
        let mut data = sent
            .chunks(speed.bits_per_symbol)
            .zip(scrambler())
            .map(|(c, flip)| {
                let label = c.iter().fold(0usize, |v, &b| v << 1 | usize::from(b));
                let p = (0..points).find(|p| p ^ p >> 1 == label).unwrap();
                Complex32::from_polar(sign(flip), TAU * p as f32 / points as f32)
            });
        let symbols: Vec<Complex32> = (0..HEADER + speed.frames * FRAME)
            .map(|i| match known(speed, i) {
                Some(v) => Complex32::new(v, 0.0),
                None => data.next().unwrap(),
            })
            .collect();
        // Pulso de raíz de coseno alzado, evaluado a 12 kHz.
        let shape = |t: f32| -> f32 {
            let a = ROLLOFF;
            if t.abs() > 6.0 {
                0.0
            } else if t.abs() < 1e-4 {
                1.0 - a + 4.0 * a / PI
            } else {
                let d = 1.0 - (4.0 * a * t).powi(2);
                let d = if d.abs() < 1e-3 { 1e-3 } else { d };
                ((PI * t * (1.0 - a)).sin() + 4.0 * a * t * (PI * t * (1.0 + a)).cos())
                    / (PI * t * d)
            }
        };
        let at = |t: f32| -> Complex32 {
            let first = (t - 6.0).ceil().max(0.0) as usize;
            let last = ((t + 6.0).floor().max(0.0) as usize).min(symbols.len() - 1);
            (first..=last)
                .map(|k| symbols[k] * shape(t - k as f32))
                .sum()
        };
        let len = (symbols.len() as f32 + 20.0) * 12_000.0 / BAUD as f32;
        (0..len as usize)
            .map(|n| {
                let t = n as f32 * BAUD as f32 / 12_000.0 - 8.0;
                let z = at(t) + at(t - echo.0) * Complex32::from_polar(echo.1, 1.0);
                let turn = (n as f64 * f64::from(CARRIER + offset) / 12_000.0).fract() as f32;
                0.2 * (z * Complex32::from_polar(1.0, TAU * turn)).re
            })
            .collect()
    }

    fn hear(audio: &[f32]) -> Vec<Packet> {
        let mut h = Hfdl::new(12_000);
        let mut out = Vec::new();
        audio.chunks(240).for_each(|c| h.process(c, &mut out));
        out
    }

    /// Un aviso de Shannon.
    fn squitter() -> Vec<u8> {
        let mut b: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(37)).collect();
        (b[0], b[1]) = (0, 0x80 | 7);
        b.extend(crc16(&b).to_le_bytes());
        b
    }

    #[test]
    fn reads_every_speed() {
        for (k, speed) in SPEEDS.iter().enumerate() {
            // Con sintonía corrida, y ruido y eco según aguante cada velocidad.
            let hard = speed.bits_per_symbol == 3;
            let echo = (2.3, if hard { 0.2 } else { 0.5 });
            let mut x = vec![0.0; 3_000 + 137 * k];
            x.extend(send(&squitter(), speed, 23.0 - 6.0 * k as f32, echo));
            x.extend([0.0; 2_000]);
            let mut n = noise(if hard { 0.02 } else { 0.08 });
            x.iter_mut().for_each(|v| *v += n());
            let got = hear(&x);
            assert_eq!(got.len(), 1, "velocidad {k}");
            assert_eq!(got[0].bytes[..66], squitter(), "velocidad {k}");
            let offset = 23.0 - 6.0 * k as f32;
            assert!(
                (got[0].offset_hz - offset).abs() < 2.0,
                "{}",
                got[0].offset_hz
            );
            let d = Reader::default().read(&got[0], 8_912_000, 5);
            assert_eq!(d[0].callsign.as_deref(), Some("Shannon"));
        }
    }

    fn with_crc(mut b: Vec<u8>) -> Vec<u8> {
        b.extend(crc16(&b).to_le_bytes());
        b
    }

    #[test]
    fn reads_logons_and_positions() {
        let mut r = Reader::default();
        let packet = |bytes| Packet {
            bytes,
            offset_hz: 0.0,
            bits_per_second: 300,
        };
        // Shannon le asigna el número 5 al avión E48BF1.
        let unit = with_crc(vec![0x9F, 0x27, 0xD1, 0x8F, 5, 0, 0, 0]);
        let mut b = with_crc(vec![1, 7, 0xFF, 0x10, unit.len() as u8 - 1]);
        b.extend(unit);
        let d = r.read(&packet(b), 1, 2);
        assert_eq!(d[0].callsign.as_deref(), Some("E48BF1"));
        assert_eq!(d[0].msg, "LOGON OK");
        // Y él manda su posición: 34,5° S, 58,25° O.
        let coded = |deg: f64| ((deg * f64::from(0x7FFFF) / 180.0).round() as i64 & 0xFFFFF) as u64;
        let place = (coded(-34.5) | coded(-58.25) << 20).to_le_bytes();
        let mut unit = vec![0x0D, 0xFF, 0xD5];
        unit.extend(b"AR1303");
        unit.extend(&place[..5]);
        unit.extend((((12 * 60 + 34) * 60 / 2) as u16).to_le_bytes());
        let unit = with_crc(unit);
        let mut b = with_crc(vec![3 | 1 << 2, 7, 5, 0, 0, 0, unit.len() as u8 - 1]);
        b.extend(unit);
        let d = r.read(&packet(b), 1, 2).remove(0);
        assert_eq!(d.callsign.as_deref(), Some("E48BF1"));
        assert_eq!(d.acars.unwrap()["flight"], "AR1303");
        assert_eq!(d.msg, "12:34:00 UTC");
        assert!((d.lat.unwrap() + 34.5).abs() < 1e-3 && (d.lon.unwrap() + 58.25).abs() < 1e-3);
    }

    #[test]
    fn noise_invents_nothing() {
        let mut n = noise(0.2);
        let x: Vec<f32> = (0..12_000 * 60).map(|_| n()).collect();
        let mut r = Reader::default();
        let got: Vec<_> = hear(&x).iter().flat_map(|p| r.read(p, 0, 0)).collect();
        assert_eq!(got, []);
    }

    /// `HFDL_RAW=archivo.raw` (16 bits, 12 kHz, en USB).
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let raw = std::fs::read(std::env::var("HFDL_RAW").unwrap()).unwrap();
        let audio: Vec<f32> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
            .collect();
        let mut r = Reader::default();
        for p in hear(&audio) {
            println!("{} b/s, {:.1} Hz", p.bits_per_second, p.offset_hz);
            println!("  {:02X?}", &p.bytes[..p.bytes.len().min(70)]);
            for d in r.read(&p, 0, 0) {
                println!("  => {}", serde_json::to_string(&d).unwrap());
            }
        }
    }
}
