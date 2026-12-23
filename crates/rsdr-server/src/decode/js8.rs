//! JS8: conversaciones por teclado sobre señales como las de FT8, de la aplicación JS8Call.
//!
//! Cada trama son 79 símbolos de 8 tonos (21 de sincronismo) que llevan 75 bits, un CRC de 12 y 87
//! de corrección de errores (LDPC). Hay cuatro velocidades, que solo cambian la duración del
//! símbolo y del ciclo, y se escuchan todas a la vez. Un mensaje largo ocupa varias tramas
//! seguidas, y solo la primera dice de quién es.
//!
//! El código de corrección, los sincronismos, el formato de los mensajes y el diccionario
//! (`assets/js8_words.z`) son los de JS8Call, © Jordan Sherer KN4CRD, GPL-3.0.

use super::DigitalMode;
use super::wsjt::{Chopper, Cycle, Period, RATE};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::protocol::Decoded;
use rustfft::FftPlanner;
use std::f32::consts::TAU;
use std::io::Read;
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::mpsc;

const SYMBOLS: usize = 79;
const DATA_SYMBOLS: usize = 58;
const PARITY: usize = 87;
/// Dónde empieza cada uno de los tres sincronismos.
const SYNC_AT: [usize; 3] = [0, 36, 72];

struct Speed {
    period: Period,
    /// Muestras por símbolo, y las que quedan al reducir la señal a su banda.
    symbol: usize,
    reduced: usize,
    /// Cuánto después de empezado el ciclo se transmite (s).
    delay: f32,
    sync: [[usize; 7]; 3],
}

const fn speed(ms: u64, symbol: usize, reduced: usize, delay: f32, sync: [[usize; 7]; 3]) -> Speed {
    Speed {
        period: Period::new(ms, &[]),
        symbol,
        reduced,
        delay,
        sync,
    }
}

const FIRST_SYNC: [[usize; 7]; 3] = [[4, 2, 5, 6, 1, 3, 0]; 3];
const OTHER_SYNC: [[usize; 7]; 3] = [
    [0, 6, 2, 3, 5, 4, 1],
    [1, 5, 0, 2, 3, 6, 4],
    [2, 5, 0, 6, 4, 1, 3],
];

/// Normal, rápida, turbo y lenta.
static SPEEDS: [Speed; 4] = [
    speed(15_000, 1920, 32, 0.5, FIRST_SYNC),
    speed(10_000, 1200, 20, 0.2, OTHER_SYNC),
    speed(6_000, 600, 12, 0.1, OTHER_SYNC),
    speed(30_000, 3840, 32, 0.5, OTHER_SYNC),
];

/// Banda en la que se buscan señales (Hz).
const BAND: std::ops::Range<f32> = 100.0..3_000.0;
const MAX_CANDIDATES: usize = 200;
/// Cuánto más fuertes que el resto tienen que ser los tonos del sincronismo.
const MIN_SYNC: f32 = 1.6;

/// Una trama recibida.
#[derive(Clone, Debug, PartialEq)]
struct Frame {
    /// Los 72 bits del mensaje, el primero el más importante, y los 3 que dicen qué trama es.
    bits: u128,
    kind: u8,
    snr: f32,
    dt: f32,
    /// Frecuencia del tono más bajo (Hz de audio).
    freq: f32,
}

/// Dónde puede haber una trama: muestra y frecuencia.
struct Candidate {
    score: f32,
    at: f32,
    freq: f32,
}

/// Todas las tramas de un ciclo.
fn receive(speed: &Speed, samples: &[f32]) -> Vec<Frame> {
    let mut planner = FftPlanner::new();
    let mut found: Vec<Frame> = Vec::new();
    let band = Band::new(speed, samples, &mut planner);
    for c in search(speed, samples, &mut planner) {
        if let Some(f) = band.decode(&c, &mut planner)
            && !found
                .iter()
                .any(|o| (o.bits, o.kind) == (f.bits, f.kind) && (o.freq - f.freq).abs() < 20.0)
        {
            found.push(f);
        }
    }
    found.sort_by(|a, b| a.freq.total_cmp(&b.freq));
    found
}

/// Busca los sincronismos en un espectrograma, con cuatro pasos por símbolo y dos por tono.
fn search(speed: &Speed, samples: &[f32], planner: &mut FftPlanner<f32>) -> Vec<Candidate> {
    const STEPS: usize = 4;
    let (symbol, step) = (speed.symbol, speed.symbol / STEPS);
    let size = 2 * symbol;
    let bin = RATE as f32 / size as f32;
    let bins = (BAND.start / bin) as usize..(BAND.end / bin) as usize;
    let fft = planner.plan_fft_forward(size);
    // Potencia de cada bin (desde el primero de la banda) en cada paso.
    let width = bins.len() + 16;
    let rows = (samples.len() - symbol) / step + 1;
    let mut power = vec![0.0f32; rows * width];
    let mut buf = vec![Complex32::default(); size];
    let mut scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
    for (r, row) in power.chunks_exact_mut(width).enumerate() {
        buf.fill(Complex32::default());
        for (b, &x) in buf.iter_mut().zip(&samples[r * step..][..symbol]) {
            b.re = x;
        }
        fft.process_with_scratch(&mut buf, &mut scratch);
        for (p, z) in row.iter_mut().zip(&buf[bins.start..]) {
            *p = z.norm_sqr();
        }
    }
    // Hasta 2,5 s antes o después de lo debido. De un sincronismo que quedó afuera se prescinde.
    let nominal = (speed.delay * RATE as f32) as isize / step as isize;
    let slack = (2.5 * RATE as f32) as isize / step as isize;
    let mut out = Vec::new();
    for b in 0..bins.len() {
        let mut best = (0.0, 0);
        for start in nominal - slack..=nominal + slack {
            let (mut tones, mut rest, mut parts) = (0.0, 0.0, 0);
            for (at, sync) in SYNC_AT.iter().zip(&speed.sync) {
                for (i, &tone) in sync.iter().enumerate() {
                    let r = start + ((at + i) * STEPS) as isize;
                    if r < 0 || r as usize >= rows {
                        continue;
                    }
                    let row = &power[r as usize * width..][..width];
                    let all: f32 = (0..8).map(|t| row[b + 2 * t]).sum();
                    tones += row[b + 2 * tone];
                    rest += all - row[b + 2 * tone];
                    parts += 1;
                }
            }
            let score = 7.0 * tones / rest.max(1e-20);
            if parts >= 14 && score > best.0 {
                best = (score, start);
            }
        }
        if best.0 > MIN_SYNC {
            out.push(Candidate {
                score: best.0,
                at: (best.1 * step as isize) as f32,
                freq: (bins.start + b) as f32 * bin,
            });
        }
    }
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out.truncate(MAX_CANDIDATES);
    out
}

/// El espectro del ciclo entero, para sacar de ahí la banda de cada candidato.
struct Band<'a> {
    speed: &'a Speed,
    spectrum: Vec<Complex32>,
    samples: usize,
}

impl<'a> Band<'a> {
    fn new(speed: &'a Speed, samples: &[f32], planner: &mut FftPlanner<f32>) -> Self {
        let mut spectrum: Vec<Complex32> = samples.iter().map(|&x| x.into()).collect();
        planner
            .plan_fft_forward(spectrum.len())
            .process(&mut spectrum);
        Self {
            speed,
            samples: spectrum.len(),
            spectrum,
        }
    }

    /// Separación entre tonos (Hz).
    fn spacing(&self) -> f32 {
        RATE as f32 / self.speed.symbol as f32
    }

    /// La señal alrededor de `center`, llevada a 0 Hz y a `reduced` muestras por símbolo.
    fn extract(&self, center: f32, planner: &mut FftPlanner<f32>) -> Vec<Complex32> {
        let n = self.samples * self.speed.reduced / self.speed.symbol;
        let middle = (center * self.samples as f32 / RATE as f32).round() as isize;
        let half = n as isize / 2;
        let mut out = vec![Complex32::default(); n];
        for k in -half..half {
            let from = middle + k;
            if (0..self.samples as isize / 2).contains(&from) {
                out[k.rem_euclid(n as isize) as usize] = self.spectrum[from as usize];
            }
        }
        planner.plan_fft_inverse(n).process(&mut out);
        out
    }

    fn decode(&self, c: &Candidate, planner: &mut FftPlanner<f32>) -> Option<Frame> {
        let per = self.speed.reduced;
        let spacing = self.spacing();
        let center = c.freq + 3.5 * spacing;
        let signal = self.extract(center, planner);
        // La potencia de un tono (en fracciones de la separación) en el símbolo que empieza en `at`.
        let power = |at: isize, tone: f32| {
            let step = Complex32::from_polar(1.0, -TAU * (tone - 3.5) / per as f32);
            let mut turn = Complex32::new(1.0, 0.0);
            let mut sum = Complex32::default();
            for i in 0..per as isize {
                if let Some(x) = usize::try_from(at + i).ok().and_then(|i| signal.get(i)) {
                    sum += x * turn;
                }
                turn *= step;
            }
            sum.norm_sqr()
        };
        let coarse = (c.at * per as f32 / self.speed.symbol as f32).round() as isize;
        let reach = per.div_ceil(4) as isize;
        let mut best = (0.0, 0, 0.0);
        for at in coarse - reach..=coarse + reach {
            for shift in [-0.25, -0.125, 0.0, 0.125, 0.25] {
                let score: f32 = SYNC_AT
                    .iter()
                    .zip(&self.speed.sync)
                    .flat_map(|(s, tones)| tones.iter().enumerate().map(move |(i, t)| (s + i, *t)))
                    .map(|(i, tone)| power(at + (i * per) as isize, tone as f32 + shift))
                    .sum();
                if score > best.0 {
                    best = (score, at, shift);
                }
            }
        }
        let (_, at, shift) = best;
        let tones: Vec<[f32; 8]> = (0..SYMBOLS)
            .map(|i| std::array::from_fn(|t| power(at + (i * per) as isize, t as f32 + shift)))
            .collect();
        let top = |row: &[f32; 8]| {
            (0..8)
                .max_by(|&a, &b| row[a].total_cmp(&row[b]))
                .unwrap_or(0)
        };
        let right = SYNC_AT
            .iter()
            .zip(&self.speed.sync)
            .flat_map(|(s, tones)| tones.iter().enumerate().map(move |(i, t)| (s + i, *t)))
            .filter(|&(i, t)| top(&tones[i]) == t)
            .count();
        if right < 7 {
            return None;
        }
        let word = correct(&tones)?;
        // La potencia de los tonos que se mandaron contra la de los demás.
        let (mut own, mut others) = (0.0, Vec::new());
        for (row, tone) in data_rows(&tones).zip(word.as_chunks::<3>().0) {
            let tone = tone.iter().fold(0, |t, &b| t << 1 | usize::from(b));
            own += row[tone] / DATA_SYMBOLS as f32;
            others.extend((0..8).filter(|&t| t != tone).map(|t| row[t]));
        }
        let middle = others.len() / 2;
        let (_, noise, _) = others.select_nth_unstable_by(middle, f32::total_cmp);
        // En ruido, la mediana de la potencia es ln 2 veces el promedio.
        let ratio = own / (*noise / std::f32::consts::LN_2).max(1e-20) - 1.0;
        let snr = 10.0 * (ratio.max(1e-3) * spacing / 2_500.0).log10();
        let message = &word[PARITY..];
        Some(Frame {
            bits: message[..72].iter().fold(0, |v, &b| v << 1 | u128::from(b)),
            kind: message[72..75].iter().fold(0, |v, &b| v << 1 | u8::from(b)),
            snr,
            dt: at as f32 * self.speed.symbol as f32 / per as f32 / RATE as f32 - self.speed.delay,
            freq: c.freq + shift * spacing,
        })
    }
}

fn data_rows(tones: &[[f32; 8]]) -> impl Iterator<Item = &[f32; 8]> {
    tones[7..36].iter().chain(&tones[43..72])
}

/// De la potencia de cada tono a los 174 bits, corregidos y con el CRC comprobado.
fn correct(tones: &[[f32; 8]]) -> Option<Vec<bool>> {
    // Cuánto más probable es que cada bit sea 1, según la amplitud y según su logaritmo.
    let soft = |f: fn(f32) -> f32| {
        let mut out: Vec<f32> = data_rows(tones)
            .flat_map(|row| {
                [4, 2, 1].map(|mask| {
                    let best = |one: bool| {
                        (0..8)
                            .filter(|t| (t & mask != 0) == one)
                            .map(|t| f(row[t]))
                            .fold(f32::MIN, f32::max)
                    };
                    best(true) - best(false)
                })
            })
            .collect();
        let spread = (out.iter().map(|v| v * v).sum::<f32>() / out.len() as f32).sqrt();
        out.iter_mut().for_each(|v| *v *= 2.83 / spread.max(1e-20));
        out
    };
    [soft(f32::sqrt), soft(|p| (p + 1e-30).ln())]
        .iter()
        .find_map(|llr| {
            let word = propagate(llr)?;
            let wrong = word
                .iter()
                .zip(llr)
                .filter(|&(b, l)| *b != (*l > 0.0))
                .count();
            (wrong < 50 && word.contains(&true) && checksum_ok(&word[PARITY..])).then_some(word)
        })
}

/// Corrección de errores por propagación de creencias.
fn propagate(llr: &[f32]) -> Option<Vec<bool>> {
    const ROUNDS: usize = 40;
    // Lo que cada control le dice a cada uno de sus bits.
    let mut said: Vec<[f32; 7]> = vec![[0.0; 7]; PARITY];
    for _ in 0..ROUNDS {
        let mut total = llr.to_vec();
        for (check, said) in CHECKS.iter().zip(&said) {
            for (&b, s) in check.iter().zip(said) {
                total[b as usize] += s;
            }
        }
        let odd = |check: &&[u8]| check.iter().filter(|&&b| total[b as usize] > 0.0).count() % 2;
        if CHECKS.iter().all(|c| odd(c) == 0) {
            return Some(total.iter().map(|&v| v > 0.0).collect());
        }
        for (check, said) in CHECKS.iter().zip(&mut said) {
            let heard: [f32; 7] = std::array::from_fn(|i| {
                check
                    .get(i)
                    .map_or(1.0, |&b| (-(total[b as usize] - said[i]) / 2.0).tanh())
            });
            for (i, said) in said.iter_mut().enumerate().take(check.len()) {
                let product: f32 = (0..check.len())
                    .filter(|&k| k != i)
                    .map(|k| heard[k])
                    .product();
                *said = -2.0 * product.clamp(-0.999_999, 0.999_999).atanh();
            }
        }
    }
    None
}

/// CRC de 12 bits de los primeros 75.
fn checksum(bits: &[bool]) -> u16 {
    let padded = bits[..75].iter().copied().chain([false; 13]);
    let rest = padded.fold(0u16, |r, b| {
        let next = (r << 1 | u16::from(b)) & 0xFFF;
        if r & 0x800 != 0 { next ^ 0xC06 } else { next }
    });
    rest ^ 42
}

fn checksum_ok(bits: &[bool]) -> bool {
    checksum(bits) == bits[75..].iter().fold(0, |v, &b| v << 1 | u16::from(b))
}

/// Qué dice una trama.
#[derive(Debug, Default, PartialEq)]
struct Content {
    text: String,
    /// Falta en las que siguen a la primera de un mensaje.
    from: Option<String>,
    to: Option<String>,
    locator: Option<String>,
}

/// Bits de `from` a `from + len` contando desde el más importante de 72.
fn field(bits: u128, from: u32, len: u32) -> u64 {
    (bits >> (72 - from - len) & ((1 << len) - 1)) as u64
}

const ALPHABET: &[u8; 39] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ /@";
/// Combinaciones de un indicativo común; las que siguen son grupos.
const CALLS: u64 = 37 * 36 * 10 * 27 * 27 * 27;
/// Cuadros posibles, y dónde empiezan los comandos que van en su lugar.
const GRIDS: u64 = 180 * 180;
const GRID_COMMANDS: u64 = GRIDS + 10;

#[rustfmt::skip]
const GROUPS: [&str; 43] = [
    "<....>", "@ALLCALL", "@JS8NET", "@DX/NA", "@DX/SA", "@DX/EU", "@DX/AS", "@DX/AF", "@DX/OC",
    "@DX/AN", "@REGION/1", "@REGION/2", "@REGION/3", "@GROUP/0", "@GROUP/1", "@GROUP/2",
    "@GROUP/3", "@GROUP/4", "@GROUP/5", "@GROUP/6", "@GROUP/7", "@GROUP/8", "@GROUP/9",
    "@COMMAND", "@CONTROL", "@NET", "@NTS", "@RESERVE/0", "@RESERVE/1", "@RESERVE/2",
    "@RESERVE/3", "@RESERVE/4", "@APRSIS", "@RAGCHEW", "@JS8", "@EMCOMM", "@ARES", "@MARS",
    "@AMRRON", "@RACES", "@RAYNET", "@RADAR", "@SKYWARN",
];

#[rustfmt::skip]
const COMMANDS: [&str; 32] = [
    " SNR?", " DIT DIT", " NACK", " HEARING?", " GRID?", ">", " STATUS?", " STATUS", " HEARING",
    " MSG", " MSG TO:", " QUERY", " QUERY MSGS", " QUERY CALL", " ", " GRID", " INFO?", " INFO",
    " FB", " HW CPY?", " SK", " RR", " QSL?", " QSL", " CMD", " SNR", " NO", " YES", " 73",
    " ACK", " AGN?", " ",
];
const SNR: usize = 25;
const ACK: usize = 29;

const CQS: [&str; 8] = [
    "CQ CQ CQ",
    "CQ DX",
    "CQ QRP",
    "CQ CONTEST",
    "CQ FIELD",
    "CQ FD",
    "CQ CQ",
    "CQ",
];

fn interpret(bits: u128, kind: u8) -> Option<Content> {
    // Las velocidades rápidas lo avisan aparte, y todo lo demás es texto.
    if kind & 4 != 0 {
        return text(words(bits, 0));
    }
    match field(bits, 0, 3) {
        0 => {
            // Baliza (HB) o llamado (CQ).
            let from = long_call(field(bits, 3, 50))?;
            let which = field(bits, 69, 3) as usize;
            let what = if field(bits, 53, 1) == 1 {
                CQS[which]
            } else {
                "HB"
            };
            let locator = grid(field(bits, 54, 15));
            Some(Content {
                text: format!("{from}: {what} {}", locator.as_deref().unwrap_or_default()),
                from: Some(from),
                to: None,
                locator,
            })
        }
        first @ (1 | 2) => {
            // Un indicativo largo, solo o en lugar del destinatario de un mensaje dirigido.
            let call = long_call(field(bits, 3, 50))?;
            let extra = field(bits, 53, 16);
            let locator = grid(extra);
            let mut text = call.clone();
            if first == 1 {
                text.push(':');
            } else if let Some(l) = &locator {
                text = format!("{text} {l}");
            } else if extra >= GRID_COMMANDS && (extra - GRID_COMMANDS) & 0x80 != 0 {
                let e = extra - GRID_COMMANDS;
                let what = if e & 0x40 != 0 { ACK } else { SNR };
                text = format!("{text}{} {:+03}", COMMANDS[what], (e & 0x3F) as i64 - 31);
            }
            let to = (first == 2).then(|| call.clone());
            Some(Content {
                text,
                from: (first == 1).then_some(call),
                to,
                locator: locator.filter(|_| first == 1),
            })
        }
        3 => {
            let from = short_call(field(bits, 3, 28), field(bits, 64, 1) == 1)?;
            let to = short_call(field(bits, 31, 28), field(bits, 65, 1) == 1)?;
            let command = field(bits, 59, 5) as usize;
            let extra = field(bits, 66, 6) as i64;
            let mut text = format!("{from}: {to}{}", COMMANDS[command]);
            if extra != 0 && matches!(command, SNR | ACK) {
                text += &format!(" {:+03}", extra - 31);
            }
            Some(Content {
                text,
                from: Some(from).filter(|f| !f.starts_with('<')),
                to: Some(to).filter(|t| !t.starts_with('<')),
                locator: None,
            })
        }
        4 | 5 => text(letters(bits)),
        _ => text(words(bits, 2)),
    }
}

fn text(text: String) -> Option<Content> {
    (!text.is_empty()).then(|| Content {
        text,
        ..Default::default()
    })
}

/// Indicativo de hasta 6 caracteres, o un grupo.
fn short_call(mut v: u64, portable: bool) -> Option<String> {
    if v > CALLS {
        return GROUPS.get((v - CALLS - 1) as usize).map(|g| g.to_string());
    }
    let mut c = [0u8; 6];
    for (i, (base, skip)) in [(27, 10), (27, 10), (27, 10), (10, 0), (36, 0), (37, 0)]
        .into_iter()
        .enumerate()
    {
        c[5 - i] = *ALPHABET.get((v % base + skip) as usize)?;
        v /= base;
    }
    let mut s = String::from_utf8_lossy(&c).to_string();
    // Los que no entran en ese formato se mandan cambiados.
    if let Some(rest) = s.strip_prefix("3D0") {
        s = format!("3DA0{rest}");
    } else if s.starts_with('Q') && s.as_bytes()[1].is_ascii_uppercase() {
        s = format!("3X{}", &s[1..]);
    }
    let s = s.trim();
    let suffix = if portable { "/P" } else { "" };
    (!s.is_empty() && !s.contains(' ')).then(|| format!("{s}{suffix}"))
}

/// Indicativo de hasta 11 caracteres, con barras.
fn long_call(mut v: u64) -> Option<String> {
    let mut c = [b' '; 11];
    for i in (0..11).rev() {
        let base = match i {
            3 | 7 => 2,
            0 => 39,
            _ => 38,
        };
        let digit = (v % base) as usize;
        c[i] = match (i, digit) {
            (3 | 7, 0) => b' ',
            (3 | 7, _) => b'/',
            _ => ALPHABET[digit],
        };
        v /= base;
    }
    let s: String = c
        .iter()
        .filter(|&&c| c != b' ')
        .map(|&c| c as char)
        .collect();
    (v == 0 && s.len() >= 3).then_some(s)
}

/// Locator de 4 caracteres.
fn grid(v: u64) -> Option<String> {
    if v >= GRIDS {
        return None;
    }
    // De norte a sur en pasos de 1°, y de este a oeste en pasos de 2°.
    let (lat, west) = (v % 180, v / 180);
    let lon = 179 - west;
    Some(format!(
        "{}{}{}{}",
        (b'A' + (lon / 10) as u8) as char,
        (b'A' + (lat / 10) as u8) as char,
        lon % 10,
        lat % 10
    ))
}

/// Los bits de texto desde `from`, sin el relleno: un 0 y todos unos hasta el final.
fn payload(bits: u128, from: u32) -> Vec<bool> {
    let mut v: Vec<bool> = (from..72).map(|i| bits >> (71 - i) & 1 == 1).collect();
    let end = v.iter().rposition(|b| !b).unwrap_or(0);
    v.truncate(end);
    v
}

/// Texto letra por letra (código de Huffman).
fn letters(bits: u128) -> String {
    #[rustfmt::skip]
    const CODES: [(char, &str); 44] = [
        (' ', "01"), ('E', "100"), ('T', "1101"), ('A', "0011"), ('O', "11111"), ('I', "11100"),
        ('N', "10111"), ('S', "10100"), ('H', "00011"), ('R', "00000"), ('D', "111011"),
        ('L', "110011"), ('C', "110001"), ('U', "101101"), ('M', "101011"), ('W', "001011"),
        ('F', "001001"), ('G', "000101"), ('Y', "000011"), ('P', "1111011"), ('B', "1111001"),
        ('.', "1110100"), ('V', "1100101"), ('K', "1100100"), ('-', "1100001"), ('+', "1100000"),
        ('?', "1011001"), ('!', "1011000"), ('"', "1010101"), ('X', "1010100"), ('0', "0010101"),
        ('J', "0010100"), ('1', "0010001"), ('Q', "0010000"), ('2', "0001001"), ('Z', "0001000"),
        ('3', "0000101"), ('5', "0000100"), ('4', "11110101"), ('9', "11110100"),
        ('8', "11110001"), ('6', "11110000"), ('7', "11101011"), ('/', "11101010"),
    ];
    let all: String = payload(bits, 2)
        .iter()
        .map(|&b| if b { '1' } else { '0' })
        .collect();
    let mut rest = all.as_str();
    let mut out = String::new();
    while let Some((c, after)) = CODES
        .iter()
        .find_map(|(c, code)| rest.strip_prefix(code).map(|r| (*c, r)))
    {
        out.push(c);
        rest = after;
    }
    out
}

/// Las palabras del diccionario, de la más común a la menos.
static WORDS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut all = String::new();
    let packed = include_bytes!("../../assets/js8_words.z");
    flate2::read::ZlibDecoder::new(&packed[..])
        .read_to_string(&mut all)
        .expect("diccionario dañado");
    all.split('\0').map(String::from).collect()
});

/// Texto por palabras: cada una va en grupos de 4 bits, el último menor que 7, y después de él
/// un bit dice si sigue un espacio.
fn words(bits: u128, from: u32) -> String {
    const LAST: usize = 7;
    const OTHER: usize = 16 - LAST;
    let bits = payload(bits, from);
    let mut rest = bits.as_slice();
    let mut out = String::new();
    // El valor de los grupos anteriores, y cuántas palabras hay más cortas.
    let (mut value, mut base, mut size) = (0, 0, LAST);
    while let Some((group, after)) = rest.split_at_checked(4) {
        let digit = group.iter().fold(0, |v, &b| v << 1 | usize::from(b));
        rest = after;
        if digit >= LAST {
            value = value * OTHER + digit - LAST;
            base += size;
            size *= OTHER;
            if base > WORDS.len() {
                break;
            }
            continue;
        }
        let Some(word) = WORDS.get(value * LAST + digit + base) else {
            break;
        };
        out += word;
        if let Some((&space, after)) = rest.split_first() {
            if space {
                out.push(' ');
            }
            rest = after;
        }
        (value, base, size) = (0, 0, LAST);
    }
    out
}

/// De quién fue la última trama en cada frecuencia, para las que siguen y no lo dicen.
#[derive(Default)]
struct Speakers(Vec<(u64, i64, String)>);

impl Speakers {
    /// El que manda `c` en `freq`, a la hora `time`. `limit`: cuánto puede haber pasado (ms).
    fn follow(&mut self, freq: u64, time: i64, limit: i64, c: &Content) -> Option<String> {
        self.0.retain(|(_, t, _)| time - t < 120_000);
        let near = |f: &u64| f.abs_diff(freq) <= 10;
        let known = self.0.iter().position(|(f, ..)| near(f));
        let from = c.from.clone().or_else(|| {
            let (_, t, call) = &self.0[known?];
            (time - t <= limit).then(|| call.clone())
        })?;
        if let Some(i) = known {
            self.0.remove(i);
        }
        self.0.push((freq, time, from.clone()));
        Some(from)
    }
}

/// Un modo en marcha: graba los ciclos de cada velocidad y los decodifica al terminar.
pub struct Js8Decoder {
    rx: Arc<crate::ReceiverHandle>,
    choppers: Vec<Chopper>,
    speakers: Arc<Mutex<Speakers>>,
    tx: mpsc::Sender<DspOutput>,
}

fn choppers() -> Vec<Chopper> {
    SPEEDS
        .iter()
        .map(|s| Chopper::new(DigitalMode::Js8, &s.period))
        .collect()
}

impl Js8Decoder {
    pub fn new(ctx: &super::Context) -> Self {
        Self {
            rx: ctx.rx.clone(),
            choppers: choppers(),
            speakers: Arc::default(),
            tx: ctx.tx.clone(),
        }
    }
}

impl super::Decoder for Js8Decoder {
    fn audio(&mut self, pcm: &[i16], dial: u64) {
        let now = self.rx.clock();
        for cycle in self.choppers.iter_mut().filter_map(|c| c.push(pcm, now)) {
            let (tx, speakers) = (self.tx.clone(), self.speakers.clone());
            tokio::spawn(async move {
                let Ok(_slot) = super::wsjt::SLOTS.acquire().await else {
                    return;
                };
                let done = tokio::task::spawn_blocking(move || decode(&cycle, dial, &speakers));
                for d in done.await.unwrap_or_default() {
                    if tx.send(DspOutput::Decoded(Box::new(d))).await.is_err() {
                        return;
                    }
                }
            });
        }
    }

    fn retune(&mut self) {
        self.choppers = choppers();
        self.speakers = Arc::default();
    }
}

fn decode(cycle: &Cycle, dial: u64, speakers: &Mutex<Speakers>) -> Vec<Decoded> {
    let Some(speed) = SPEEDS.iter().find(|s| s.period == *cycle.period) else {
        return Vec::new();
    };
    let samples: Vec<f32> = cycle.samples.iter().map(|&s| s.into()).collect();
    let mut speakers = speakers.lock().expect("lock");
    receive(speed, &samples)
        .into_iter()
        .filter_map(|f| {
            let c = interpret(f.bits, f.kind)?;
            let freq = dial + f.freq.round() as u64;
            // Puede faltar una trama en el medio.
            let limit = 2 * speed.period.ms as i64;
            Some(Decoded {
                mode: DigitalMode::Js8.name().into(),
                time: cycle.start_ms,
                db: Some(f.snr.round()),
                dt: Some((f.dt * 10.0).round() / 10.0),
                freq,
                callsign: speakers.follow(freq, cycle.start_ms, limit, &c),
                callee: c.to,
                locator: c.locator,
                msg: c.text.trim_end().to_string(),
                ..Default::default()
            })
        })
        .collect()
}

/// Los bits que controla cada una de las 87 ecuaciones del código.
#[rustfmt::skip]
const CHECKS: [&[u8]; PARITY] = [
    &[0, 29, 59, 88, 117, 146],
    &[1, 30, 60, 89, 118, 146],
    &[2, 31, 61, 90, 119, 147],
    &[3, 32, 62, 91, 120, 148],
    &[1, 33, 63, 92, 121, 149],
    &[4, 32, 64, 93, 122, 147],
    &[5, 33, 65, 94, 123, 150],
    &[6, 34, 66, 95, 119, 151],
    &[7, 35, 67, 96, 124, 152],
    &[8, 36, 68, 97, 125, 151],
    &[9, 37, 69, 98, 126, 153],
    &[10, 38, 70, 99, 125, 154],
    &[11, 39, 60, 100, 127, 144],
    &[9, 32, 59, 94, 127, 155],
    &[12, 40, 71, 96, 125, 156],
    &[12, 41, 72, 89, 128, 155],
    &[13, 38, 73, 98, 129, 157],
    &[14, 42, 74, 101, 130, 158],
    &[15, 42, 70, 102, 117, 159],
    &[16, 43, 75, 97, 129, 155],
    &[17, 44, 59, 95, 131, 160],
    &[18, 45, 72, 82, 132, 161],
    &[11, 37, 76, 101, 133, 162],
    &[18, 46, 77, 103, 134, 146],
    &[0, 31, 76, 104, 135, 163],
    &[19, 47, 72, 105, 122, 162],
    &[20, 40, 78, 106, 136, 164],
    &[21, 41, 65, 107, 137, 151],
    &[17, 41, 79, 108, 138, 153],
    &[22, 48, 80, 109, 134, 165],
    &[15, 49, 81, 90, 128, 157],
    &[2, 47, 62, 106, 123, 166],
    &[5, 50, 66, 110, 133, 154],
    &[23, 34, 76, 99, 121, 161],
    &[19, 44, 75, 111, 139, 156],
    &[20, 35, 63, 91, 129, 158],
    &[7, 51, 82, 110, 117, 165],
    &[20, 52, 83, 112, 137, 167],
    &[24, 50, 78, 88, 121, 157],
    &[21, 43, 74, 106, 132, 154, 171],
    &[8, 53, 83, 89, 140, 168],
    &[21, 53, 84, 109, 135, 160],
    &[7, 36, 64, 101, 128, 169],
    &[18, 38, 84, 113, 138, 149],
    &[25, 54, 70, 92, 141, 166],
    &[26, 55, 64, 95, 132, 159, 173],
    &[27, 30, 85, 99, 116, 170],
    &[27, 51, 69, 103, 131, 143],
    &[23, 56, 67, 94, 136, 141],
    &[6, 29, 71, 109, 142, 150],
    &[3, 50, 75, 114, 126, 167],
    &[15, 44, 86, 113, 124, 171],
    &[14, 29, 85, 114, 122, 149],
    &[22, 45, 63, 90, 143, 172],
    &[22, 34, 74, 112, 144, 152],
    &[13, 40, 86, 107, 116, 148, 169],
    &[24, 39, 84, 93, 123, 158],
    &[24, 57, 68, 115, 142, 173],
    &[28, 42, 60, 115, 131, 161],
    &[14, 57, 87, 111, 120, 163],
    &[3, 58, 71, 113, 118, 162, 172],
    &[26, 46, 85, 97, 133, 152],
    &[4, 43, 77, 108, 140],
    &[9, 45, 68, 102, 135, 164],
    &[8, 49, 58, 92, 127, 163],
    &[13, 56, 57, 108, 119, 165],
    &[16, 54, 61, 115, 124, 153],
    &[2, 53, 69, 100, 139, 169],
    &[0, 35, 81, 107, 126, 173],
    &[4, 52, 80, 104, 139],
    &[28, 52, 66, 98, 141, 172],
    &[17, 48, 73, 96, 114, 166],
    &[1, 56, 62, 102, 137, 156],
    &[25, 37, 78, 111, 134, 170],
    &[10, 51, 65, 87, 118, 147],
    &[19, 39, 67, 116, 140, 159],
    &[10, 47, 80, 88, 145, 168],
    &[28, 46, 79, 91, 145, 171],
    &[5, 31, 86, 103, 144, 168],
    &[26, 33, 73, 105, 130, 164],
    &[11, 55, 83, 87, 138],
    &[12, 55, 61, 110, 145, 170],
    &[25, 36, 79, 104, 143, 150],
    &[16, 30, 81, 112, 120, 160],
    &[27, 48, 58, 93, 136],
    &[6, 54, 82, 100, 130, 167],
    &[23, 49, 77, 105, 142, 148],
];

#[cfg(test)]
mod tests {
    use super::super::fsk::testing::noise;
    use super::*;

    /// La matriz con la que se transmite; la de recepción es `CHECKS`.
    const GENERATOR: [u128; PARITY] = [
        0x23bba830e23b6b6f50982e,
        0x1f8e55da218c5df3309052,
        0xca7b3217cd92bd59a5ae20,
        0x56f78313537d0f4382964e,
        0x6be396b5e2e819e373340c,
        0x293548a138858328af4210,
        0xcb6c6afcdc28bb3f7c6e86,
        0x3f2a86f5c5bd225c961150,
        0x849dd2d63673481860f62c,
        0x56cdaec6e7ae14b43feeee,
        0x04ef5cfa3766ba778f45a4,
        0xc525ae4bd4f627320a3974,
        0x41fd9520b2e4abeb2f989c,
        0x7fb36c24085a34d8c1dbc4,
        0x40fc3e44bb7d2bb2756e44,
        0xd38ab0a1d2e52a8ec3bc76,
        0x3d0f929ef3949bd84d4734,
        0x45d3814f504064f80549ae,
        0xf14dbf263825d0bd04b05e,
        0xdb714f8f64e8ac7af1a76e,
        0x8d0274de71e7c1a8055eb0,
        0x51f81573dd4049b082de14,
        0xd8f937f31822e57c562370,
        0xb6537f417e61d1a7085336,
        0xecbd7c73b9cd34c3720c8a,
        0x3d188ea477f6fa41317a4e,
        0x1ac4672b549cd6dba79bcc,
        0xa377253773ea678367c3f6,
        0x0dbd816fba1543f721dc72,
        0xca4186dd44c3121565cf5c,
        0x29c29dba9c545e267762fe,
        0x1616d78018d0b4745ca0f2,
        0xfe37802941d66dde02b99c,
        0xa9fa8e50bcb032c85e3304,
        0x83f640f1a48a8ebc0443ea,
        0x3776af54ccfbae916afde6,
        0xa8fc906976c35669e79ce0,
        0xf08a91fb2e1f78290619a8,
        0xcc9da55fe046d0cb3a770c,
        0xd36d662a69ae24b74dcbd8,
        0x40907b01280f03c0323946,
        0xd037db825175d851f3af00,
        0x1bf1490607c54032660ede,
        0x0af7723161ec223080be86,
        0xeca9afa0f6b01d92305edc,
        0x7a8dec79a51e8ac5388022,
        0x9059dfa2bb20ef7ef73ad4,
        0x6abb212d9739dfc02580f2,
        0xf6ad4824b87c80ebfce466,
        0xd747bfc5fd65ef70fbd9bc,
        0x612f63acc025b6ab476f7c,
        0x05209a0abb530b9e7e34b0,
        0x45b7ab6242b77474d9f11a,
        0x6c280d2a0523d9c4bc5946,
        0xf1627701a2d692fd9449e6,
        0x8d9071b7e7a6a2eed6965e,
        0xbf4f56e073271f6ab4bf80,
        0xc0fc3ec4fb7d2bb2756644,
        0x57da6d13cb96a7689b2790,
        0xa9fa2eefa6f8796a355772,
        0x164cc861bdd803c547f2ac,
        0xcc6de59755420925f90ed2,
        0xa0c0033a52ab6299802fd2,
        0xb274db8abd3c6f396ea356,
        0x97d4169cb33e7435718d90,
        0x81cfc6f18c35b1e1f17114,
        0x481a2a0df8a23583f82d6c,
        0x081c29a10d468ccdbcecb6,
        0x2c4142bf42b01e71076acc,
        0xa6573f3dc8b16c9d19f746,
        0xc87af9a5d5206abca532a8,
        0x012dee2198eba82b19a1da,
        0xb1ca4ea2e3d173bad4379c,
        0xb33ec97be83ce413f9acc8,
        0x5b0f7742bca86b8012609a,
        0x37d8e0af9258b9e8c5f9b2,
        0x35ad3fb0faeb5f1b0c30dc,
        0x6114e08483043fd3f38a8a,
        0xcd921fdf59e882683763f6,
        0x95e45ecd0135aca9d6e6ae,
        0x2e547dd7a05f6597aac516,
        0x14cd0f642fc0c5fe3a65ca,
        0x3a0a1dfd7eee29c2e827e0,
        0xc8b5dffc335095dcdcaf2a,
        0x3dd01a59d86310743ec752,
        0x8abdb889efbe39a510a118,
        0x3f231f212055371cf3e2a2,
    ];

    /// Los 12 caracteres con los que JS8Call muestra una trama.
    fn parse(s: &str) -> u128 {
        const CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz-+";
        s.bytes().fold(0, |v, c| {
            v << 6 | CHARS.iter().position(|&x| x == c).unwrap() as u128
        })
    }

    fn encode(speed: &Speed, bits: u128, kind: u8) -> Vec<usize> {
        let mut message: Vec<bool> = (0..72).rev().map(|i| bits >> i & 1 == 1).collect();
        message.extend((0..3).rev().map(|i| kind >> i & 1 == 1));
        let crc = checksum(&message);
        message.extend((0..12).rev().map(|i| crc >> i & 1 == 1));
        let mut word: Vec<bool> = GENERATOR
            .iter()
            .map(|row| {
                let ones = (0..87).filter(|&j| message[j] && row >> (87 - j) & 1 == 1);
                ones.count() % 2 == 1
            })
            .collect();
        word.extend(message);
        for check in CHECKS {
            assert_eq!(check.iter().filter(|&&b| word[b as usize]).count() % 2, 0);
        }
        let data: Vec<usize> = word
            .chunks(3)
            .map(|c| c.iter().fold(0, |v, &b| v << 1 | usize::from(b)))
            .collect();
        [
            &speed.sync[0][..],
            &data[..29],
            &speed.sync[1],
            &data[29..],
            &speed.sync[2],
        ]
        .concat()
    }

    /// Suma una trama a `out`. `snr` en 2500 Hz, contra ruido de desvío 1.
    fn send(out: &mut [f32], speed: &Speed, tones: &[usize], freq: f32, start: f32, snr: f32) {
        let amplitude = (2.0 * 10f32.powf(snr / 10.0) * 2_500.0 / 6_000.0).sqrt();
        let mut phase = 0.0;
        let from = (start * RATE as f32) as usize;
        for (i, x) in out[from..].iter_mut().enumerate() {
            let Some(&tone) = tones.get(i / speed.symbol) else {
                break;
            };
            let f = freq + tone as f32 * RATE as f32 / speed.symbol as f32;
            phase = (phase + TAU * f / RATE as f32) % TAU;
            *x += amplitude * phase.sin();
        }
    }

    fn air(speed: &Speed) -> Vec<f32> {
        noise((speed.period.ms * 12) as usize, 1.0)
    }

    /// Tramas recibidas de verdad, con lo que tienen que decir (de las pruebas de js8py).
    #[test]
    fn real_frames() {
        for (frame, kind, text) in [
            ("iXvZfxW3Sju+", 2, "KALHSPERA VNE"),
            ("YNlWl7V+Uw-j", 0, "F DIGI TOO DM7"),
            ("qBdgE+EP++++", 2, "IN ITALY TODAY"),
            ("ViZoThL+C+aL", 3, "G0CQZ: DF4MJ SNR -10"),
            ("QrqjshWc6lq0", 3, "DG3EK: DM5CQ ACK"),
            ("Tuj1fVGGPoy0", 1, "RV4CQ: @APRSIS GRID"),
            ("R43a8hMPfZqV", 3, "EI2GYB: DF7FR ACK +00"),
            ("VkrOrOOSTgK0", 1, "M0SUY: SV1GGY>"),
            ("2jNlWSPIPQ-W", 3, "LZ1CWK: CQ CQ CQ KN32"),
            ("1-ckNKyPOVwh", 3, "G0CQZ: HB IO91"),
            ("1mqQJL8Bv++u", 3, "EA3ENR: CQ CQ CQ "),
            ("BYh0otuHOS3G", 1, "SP5GSM:"),
            ("B8giaUqYuUtG", 1, "PE75OUW:"),
            ("H-jnbQvYe+ke", 2, "G0WZM/A ACK -04"),
        ] {
            assert_eq!(interpret(parse(frame), kind).unwrap().text, text);
        }
    }

    #[test]
    fn reads_every_speed_in_noise() {
        let bits = parse("2jNlWSPIPQ-W");
        for (speed, weakest) in SPEEDS.iter().zip([-18.5, -16.5, -13.5, -21.5]) {
            let mut x = air(speed);
            let one = encode(speed, bits, 3);
            let two = encode(speed, parse("ViZoThL+C+aL"), 3);
            send(&mut x, speed, &one, 1_234.0, speed.delay + 0.3, weakest);
            send(&mut x, speed, &two, 2_001.3, speed.delay, -5.0);
            let list = receive(speed, &x);
            let texts: Vec<_> = list
                .iter()
                .map(|f| interpret(f.bits, f.kind).unwrap().text)
                .collect();
            assert_eq!(
                texts,
                ["LZ1CWK: CQ CQ CQ KN32", "G0CQZ: DF4MJ SNR -10"],
                "{} ms",
                speed.period.ms
            );
            assert!((list[0].freq - 1_234.0).abs() < 4.0, "{:?}", list[0]);
            assert!((list[0].dt - 0.3).abs() < 0.05, "{:?}", list[0]);
            assert!((list[0].snr - weakest).abs() < 2.5, "{:?}", list[0]);
            assert!((list[1].snr + 5.0).abs() < 2.0, "{:?}", list[1]);
        }
    }

    /// Qué parte de las tramas se lee según la fuerza de la señal.
    #[test]
    #[ignore = "es una medición"]
    fn sensitivity() {
        let bits = parse("2jNlWSPIPQ-W");
        for (speed, middle) in SPEEDS.iter().zip([-20.0, -18.0, -15.0, -23.0]) {
            for snr in [-1.0, 0.0, 1.0].map(|d| middle + d) {
                let trial = |i: u32| {
                    // El ruido de prueba es siempre el mismo: se corre para que cambie.
                    let mut x = noise((speed.period.ms * 12) as usize + 7_919 * 12, 1.0);
                    x.drain(..7_919 * i as usize);
                    x.truncate((speed.period.ms * 12) as usize);
                    let tones = encode(speed, bits, 3);
                    let at = speed.delay + 0.013 * i as f32;
                    send(&mut x, speed, &tones, 1_000.0 + 101.3 * i as f32, at, snr);
                    receive(speed, &x).iter().any(|f| f.bits == bits)
                };
                let ok = std::thread::scope(|s| {
                    let all: Vec<_> = (0..12)
                        .map(|i| {
                            s.spawn({
                                let t = &trial;
                                move || t(i)
                            })
                        })
                        .collect();
                    all.into_iter()
                        .map(|t| t.join().unwrap())
                        .filter(|&b| b)
                        .count()
                });
                println!("{} ms, {snr} dB: {ok}/12", speed.period.ms);
            }
        }
    }

    #[test]
    #[ignore = "es una medición"]
    fn false_alarms() {
        let speed = &SPEEDS[0];
        let whole = noise(12 * 6 * 180_000, 1.0);
        let found: usize = std::thread::scope(|s| {
            let all: Vec<_> = whole
                .chunks(6 * 180_000)
                .map(|c| {
                    s.spawn(|| {
                        c.chunks(180_000)
                            .map(|x| receive(speed, x).len())
                            .sum::<usize>()
                    })
                })
                .collect();
            all.into_iter().map(|t| t.join().unwrap()).sum()
        });
        println!("tramas inventadas en 18 minutos de ruido: {found}");
    }

    #[test]
    fn noise_invents_nothing() {
        for speed in &SPEEDS {
            assert_eq!(receive(speed, &air(speed)), []);
        }
    }

    #[test]
    fn long_messages_keep_their_sender() {
        let mut s = Speakers::default();
        let first = interpret(parse("ViZoThL+C+aL"), 1).unwrap();
        let more = interpret(parse("qBdgE+EP++++"), 2).unwrap();
        assert_eq!(s.follow(1_000, 0, 30_000, &first).as_deref(), Some("G0CQZ"));
        assert_eq!(
            s.follow(1_002, 15_000, 30_000, &more).as_deref(),
            Some("G0CQZ")
        );
        assert_eq!(s.follow(1_300, 15_000, 30_000, &more), None);
        assert_eq!(s.follow(1_002, 60_000, 30_000, &more), None);
    }
}
