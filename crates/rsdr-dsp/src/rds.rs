//! RDS: los datos que las FM comerciales mandan junto con el audio, en una subportadora de
//! 57 kHz (nombre de la radio, texto, tipo de programa). Norma IEC 62106.
//!
//! La señal es BPSK de 1187,5 bit/s con código Manchester y codificación diferencial. Los datos
//! van en grupos de 4 bloques de 26 bits: 16 de datos y 10 de control.

use crate::fir::Decimator;
use crate::resample::Resampler;
use num_complex::Complex32;
use std::collections::VecDeque;
use std::f64::consts::PI;

const CARRIER: f64 = 57_000.0;
const BAUD: f64 = 1187.5;
/// Muestras por bit después de bajar la subportadora a 0 Hz.
const SPS: usize = 16;
/// Mitad del largo del filtro de un bit, en muestras.
const HALF: usize = 24;
/// Bits por bloque.
const BLOCK: u64 = 26;
/// Sin señal de RDS durante estos bits (10 s), los datos ya no valen.
const LOST: u64 = 11_875;

/// Datos de la radio sintonizada.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Station {
    /// Código que identifica a la radio (PI).
    pub pi: u16,
    /// Nombre, de hasta 8 letras. Algunas radios lo van cambiando para mandar un texto.
    pub name: Option<String>,
    /// Texto libre, de hasta 64 letras: suele ser la canción.
    pub text: Option<String>,
    /// Tipo de programa (0 = no informa).
    pub program: u8,
    /// La radio da información del tránsito, y la está dando ahora.
    pub traffic: bool,
    pub announcement: bool,
}

/// Decodificador de RDS: recibe la señal de FM demodulada, sin de-énfasis.
pub struct Rds {
    phase: f64,
    step: f64,
    decimator: Decimator,
    resamplers: [Resampler; 2],
    bits: BitSync,
    blocks: BlockSync,
    station: StationData,
}

impl Rds {
    pub fn new(rate: f64) -> Self {
        let decim = ((rate / 40_000.0) as usize).max(1);
        let low = rate / decim as f64;
        let resampler = || Resampler::new(low, BAUD * SPS as f64, 2400.0);
        Self {
            phase: 0.0,
            step: CARRIER / rate,
            decimator: Decimator::new(rate, decim, 3000.0),
            resamplers: [resampler(), resampler()],
            bits: BitSync::new(),
            blocks: BlockSync::default(),
            station: StationData::default(),
        }
    }

    /// Lo que se sabe de la radio; `None` si no manda RDS o todavía no se pudo leer.
    pub fn station(&self) -> Option<&Station> {
        self.station.current.as_ref()
    }

    pub fn process(&mut self, mpx: &[f32]) {
        let mixed: Vec<Complex32> = mpx
            .iter()
            .map(|&x| {
                let c = Complex32::from_polar(x, (-2.0 * PI * self.phase) as f32);
                self.phase = (self.phase + self.step).fract();
                c
            })
            .collect();
        let mut low = Vec::new();
        self.decimator.process(&mixed, &mut low);
        let [mut re, mut im] = [Vec::new(), Vec::new()];
        let part = |f: fn(&Complex32) -> f32| low.iter().map(f).collect::<Vec<_>>();
        self.resamplers[0].process(&part(|c| c.re), &mut re);
        self.resamplers[1].process(&part(|c| c.im), &mut im);
        for (re, im) in re.into_iter().zip(im) {
            let Some(bit) = self.bits.push(Complex32::new(re, im)) else {
                continue;
            };
            if let Some(group) = self.blocks.push(bit) {
                self.station.group(&group);
            }
            if self.blocks.idle() > LOST {
                self.station = StationData::default();
            }
        }
    }
}

/// Forma de un bit: dos pulsos opuestos, separados medio bit (norma, apartado 4.1).
fn pulse() -> Vec<f32> {
    // Pulso cuyo espectro es cos(πf/(4·BAUD)) hasta 2·BAUD; `t` en bits.
    let half = |t: f64| {
        (0..200)
            .map(|i| {
                let f = (i as f64 + 0.5) / 100.0;
                (PI * f / 4.0).cos() * (2.0 * PI * f * t).cos()
            })
            .sum::<f64>()
    };
    let taps: Vec<f64> = (0..=2 * HALF)
        .map(|i| (i as f64 - HALF as f64) / SPS as f64)
        .map(|t| half(t + 0.25) - half(t - 0.25))
        .collect();
    let norm = taps.iter().map(|x| x * x).sum::<f64>().sqrt();
    taps.iter().map(|x| (x / norm) as f32).collect()
}

/// De las muestras a los bits: filtro adaptado, reloj y fase de la portadora.
struct BitSync {
    taps: Vec<f32>,
    buf: VecDeque<Complex32>,
    /// Posición dentro del bit de la muestra actual.
    pos: usize,
    /// Energía media en cada posición: la mayor es la del centro del bit.
    energy: [f32; SPS],
    /// Muestras que faltan para leer el próximo bit.
    wait: usize,
    phase: f32,
    freq: f32,
    level: f32,
    last: bool,
}

impl BitSync {
    fn new() -> Self {
        Self {
            taps: pulse(),
            buf: VecDeque::from(vec![Complex32::default(); 2 * HALF + 1]),
            pos: 0,
            energy: [0.0; SPS],
            wait: SPS,
            phase: 0.0,
            freq: 0.0,
            level: 0.0,
            last: false,
        }
    }

    fn push(&mut self, x: Complex32) -> Option<bool> {
        self.buf.pop_front();
        self.buf.push_back(x);
        let y: Complex32 = self.buf.iter().zip(&self.taps).map(|(c, t)| c * t).sum();
        self.pos = (self.pos + 1) % SPS;
        let e = &mut self.energy[self.pos];
        *e += (y.norm_sqr() - *e) / 64.0;

        self.wait -= 1;
        if self.wait > 0 {
            return None;
        }
        // El reloj sigue al centro del bit de a una muestra, para no saltearse ni repetir bits.
        let best = (0..SPS).max_by(|&a, &b| self.energy[a].total_cmp(&self.energy[b]))?;
        self.wait = match (best + SPS - self.pos) % SPS {
            0 => SPS,
            ahead if ahead <= SPS / 2 => SPS + 1,
            _ => SPS - 1,
        };

        let z = y * Complex32::from_polar(1.0, -self.phase);
        self.level += (z.norm() - self.level) / 32.0;
        let err = (z.im * z.re.signum() / self.level.max(1e-12)).clamp(-1.0, 1.0);
        // Hasta 12 Hz: el error de un RTL-SDR común en 57 kHz.
        self.freq = (self.freq + 0.003 * err).clamp(-0.063, 0.063);
        self.phase = (self.phase + self.freq + 0.08 * err) % (2.0 * PI as f32);
        let level = z.re > 0.0;
        let bit = level != self.last;
        self.last = level;
        Some(bit)
    }
}

/// Lo que se suma al control de cada bloque para reconocerlo: A, B, C, D y C'.
const OFFSETS: [u16; 5] = [0x0FC, 0x198, 0x168, 0x1B4, 0x350];
const C2: usize = 4;

/// Control de 10 bits de un bloque; de uno sin errores queda su `OFFSETS`.
const fn syndrome(block: u32) -> u16 {
    let mut x = block;
    let mut i = 25;
    while i >= 10 {
        if x >> i & 1 == 1 {
            x ^= 0x5B9 << (i - 10);
        }
        i -= 1;
    }
    x as u16
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Block {
    data: u16,
    /// Llegó sin errores (y no corregido).
    clean: bool,
}

/// Lee un bloque, corrigiendo hasta 2 bits seguidos: con más, se inventan datos.
fn read(block: u32, offset: usize) -> Option<Block> {
    let s = syndrome(block) ^ OFFSETS[offset];
    if s == 0 {
        return Some(Block {
            data: (block >> 10) as u16,
            clean: true,
        });
    }
    let errors = (0..26).map(|i| 1 << i).chain((0..25).map(|i| 3 << i));
    errors
        .into_iter()
        .find(|&e| syndrome(e) == s)
        .map(|e| Block {
            data: ((block ^ e) >> 10) as u16,
            clean: false,
        })
}

type Group = [Option<Block>; 4];

/// Encuentra dónde empieza cada bloque y arma los grupos.
#[derive(Default)]
struct BlockSync {
    reg: u32,
    count: u64,
    synced: bool,
    /// Bloque que sigue (0 a 3) y bits que le faltan.
    next: usize,
    left: u64,
    /// Bloques reconocidos mientras se busca: cuándo terminó cada uno y cuál es.
    seen: VecDeque<(u64, usize)>,
    group: Group,
    /// Si los últimos bloques llegaron sin errores.
    clean: VecDeque<bool>,
    /// Último bloque sin errores, en bits desde el comienzo.
    last_clean: u64,
}

impl BlockSync {
    /// Bloques que se miran para saber si la recepción es buena.
    const WINDOW: usize = 25;

    /// Bits desde el último bloque sin errores.
    fn idle(&self) -> u64 {
        self.count - self.last_clean
    }

    fn push(&mut self, bit: bool) -> Option<Group> {
        self.reg = (self.reg << 1 | bit as u32) & 0x3FF_FFFF;
        self.count += 1;
        if !self.synced {
            self.search();
            return None;
        }
        self.left -= 1;
        if self.left > 0 {
            return None;
        }
        self.left = BLOCK;
        let i = self.next;
        self.next = (i + 1) % 4;
        // El tercer bloque de los grupos de versión B es otra copia del código de la radio.
        let version_b = self.group[1].is_some_and(|b| b.data & 0x800 != 0);
        let offset = if i == 2 && version_b { C2 } else { i };
        let block = read(self.reg, offset);
        let clean = block.is_some_and(|b| b.clean);
        if clean {
            self.last_clean = self.count;
        }
        self.clean.push_back(clean);
        if self.clean.len() > Self::WINDOW {
            self.clean.pop_front();
        }
        let good = self.clean.iter().filter(|c| **c).count();
        if self.clean.len() == Self::WINDOW && good < 3 {
            *self = Self {
                reg: self.reg,
                count: self.count,
                last_clean: self.last_clean,
                ..Self::default()
            };
            return None;
        }
        // Con mala recepción las correcciones suelen ser casualidad.
        let trust = 2 * good >= self.clean.len();
        self.group[i] = block.filter(|b| b.clean || trust);
        (i == 3).then(|| std::mem::take(&mut self.group))
    }

    /// Dos bloques que se siguen a la distancia justa: ahí está el comienzo.
    fn search(&mut self) {
        let s = syndrome(self.reg);
        let Some(kind) = OFFSETS.iter().position(|&o| o == s) else {
            return;
        };
        let kind = if kind == C2 { 2 } else { kind };
        let now = self.count;
        self.seen.retain(|&(t, _)| now - t <= 6 * BLOCK);
        let follows = self.seen.iter().any(|&(t, k)| {
            let d = now - t;
            d.is_multiple_of(BLOCK) && (k as u64 + d / BLOCK) % 4 == kind as u64
        });
        if follows {
            self.synced = true;
            self.next = (kind + 1) % 4;
            self.left = BLOCK;
            self.seen.clear();
        } else {
            self.seen.push_back((now, kind));
        }
    }
}

/// Lo que se va sabiendo de la radio a medida que llegan los grupos.
#[derive(Default)]
struct StationData {
    current: Option<Station>,
    /// Código leído último y cuántas veces seguidas.
    pi: (u16, u32),
    program: Option<u8>,
    announcement: Option<bool>,
    name: Segments,
    text: Segments,
    /// Cambia cuando la radio empieza un texto nuevo.
    text_flag: Option<bool>,
}

impl StationData {
    fn group(&mut self, g: &Group) {
        if let Some(a) = g[0].filter(|b| b.clean) {
            self.pi = if self.pi.0 == a.data {
                (a.data, self.pi.1 + 1)
            } else {
                (a.data, 1)
            };
            // Dos lecturas iguales para creerle; tres para pasar de una radio a otra.
            let known = self.current.as_ref().map(|s| s.pi);
            if known != Some(a.data) && self.pi.1 >= if known.is_some() { 3 } else { 2 } {
                *self = Self {
                    current: Some(Station {
                        pi: a.data,
                        ..Station::default()
                    }),
                    pi: self.pi,
                    ..Self::default()
                };
            }
        }
        let (Some(station), Some(b)) = (&mut self.current, g[1]) else {
            return;
        };
        // Este grupo puede ser de otra radio, si se acaba de cambiar.
        if g[0].is_some_and(|a| a.data != station.pi) {
            return;
        }
        let b = b.data;
        let program = (b >> 5 & 31) as u8;
        if self.program.replace(program) == Some(program) {
            station.program = program;
            station.traffic = b & 0x400 != 0;
        }
        let version_b = b & 0x800 != 0;
        let [c, d] = [g[2], g[3]].map(|x| x.map(|x| x.data.to_be_bytes()));
        match b >> 12 {
            0 => {
                let on = b & 0x10 != 0 && b & 0x400 != 0;
                if self.announcement.replace(on) == Some(on) {
                    station.announcement = on;
                }
                if let Some(d) = d {
                    self.name.put((b & 3) as usize, &d);
                    if let Some(name) = self.name.whole(4) {
                        station.name = Some(name).filter(|n| !n.is_empty());
                    }
                }
            }
            2 => {
                let flag = b & 0x10 != 0;
                if self.text_flag.replace(flag) != Some(flag) {
                    self.text = Segments::default();
                }
                let i = (b & 15) as usize;
                let wrapped = match (c, d) {
                    (_, Some(d)) if version_b => self.text.put(i, &d),
                    (Some(c), Some(d)) if !version_b => self.text.put(i, &[c, d].concat()),
                    _ => return,
                };
                if let Some(text) = self.text.ended().or_else(|| {
                    // Sin marca de final, termina donde vuelve a empezar.
                    wrapped.and_then(|count| self.text.whole(count))
                }) {
                    station.text = Some(text).filter(|t| !t.is_empty());
                }
            }
            _ => {}
        }
    }
}

/// Un texto que llega de a pedazos, repetido una y otra vez.
#[derive(Default)]
struct Segments {
    /// Letras de cada pedazo y en qué vuelta llegó.
    parts: [Option<(Vec<u8>, u32)>; 16],
    turn: u32,
    last: usize,
}

impl Segments {
    /// Anota un pedazo. Si con él empieza otra vuelta, devuelve cuántos tenía el texto.
    fn put(&mut self, i: usize, chars: &[u8]) -> Option<usize> {
        let wrapped = i < self.last;
        let count = self.parts.iter().rposition(Option::is_some).map(|n| n + 1);
        self.turn += wrapped as u32;
        self.last = i;
        let turn = self.turn;
        // Si cambió, el texto es otro: lo de las vueltas anteriores ya no sirve.
        if self.parts[i].as_ref().is_some_and(|(old, _)| old != chars) {
            for p in &mut self.parts {
                p.take_if(|(_, t)| *t != turn);
            }
        }
        self.parts[i] = Some((chars.to_vec(), turn));
        count.filter(|_| wrapped)
    }

    /// El texto de `count` pedazos, si están todos.
    fn whole(&self, count: usize) -> Option<String> {
        let mut bytes = Vec::new();
        for p in &self.parts[..count] {
            bytes.extend_from_slice(&p.as_ref()?.0);
        }
        Some(decode(&bytes))
    }

    /// El texto hasta la marca de final, si ya llegó entero.
    fn ended(&self) -> Option<String> {
        let end = self
            .parts
            .iter()
            .position(|p| p.as_ref().is_some_and(|(c, _)| c.contains(&0x0D)))?;
        self.whole(end + 1)
    }
}

/// Letras de RDS desde 0x80 (norma, anexo E); hasta ahí son las de ASCII.
const CHARS: &str = "áàéèíìóòúùÑÇŞß¡Ĳâäêëîïôöûüñçşǧıĳªα©‰Ǧěňőπ€£$←↑→↓º¹²³±İńűµ¿÷°¼½¾§\
ÁÀÉÈÍÌÓÒÚÙŘČŠŽĐĿÂÄÊËÎÏÔÖÛÜřčšžđŀÃÅÆŒŷÝÕØÞŊŔĆŚŹŦðãåæœŵýõøþŋŕćśźŧ";

fn decode(bytes: &[u8]) -> String {
    let text: String = bytes
        .iter()
        .take_while(|&&b| b != 0x0D)
        .map(|&b| match b {
            0x20..=0x7E => b as char,
            0x80.. => CHARS.chars().nth(b as usize - 0x80).unwrap_or(' '),
            _ => ' ',
        })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DemodChain, DemodParams, Mode};

    const RATE: f64 = 200_000.0;

    /// Ruido gaussiano repetible.
    fn noise(seed: u32) -> impl FnMut() -> f32 {
        let mut s = seed;
        move || {
            (0..12)
                .map(|_| {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    s as f32 / u32::MAX as f32
                })
                .sum::<f32>()
                - 6.0
        }
    }

    fn block(data: u16, offset: usize) -> u32 {
        let x = (data as u32) << 10;
        x | (syndrome(x) ^ OFFSETS[offset]) as u32
    }

    fn group(pi: u16, b: u16, c: u16, d: u16) -> [u32; 4] {
        [block(pi, 0), block(b, 1), block(c, 2), block(d, 3)]
    }

    fn pair(s: &[u8], i: usize) -> u16 {
        let at = |i| *s.get(i).unwrap_or(&b' ') as u16;
        at(i) << 8 | at(i + 1)
    }

    /// Una vuelta con el nombre y el texto (PTY 10, con información del tránsito).
    fn station(pi: u16, name: &[u8], text: &[u8], flag: bool) -> Vec<[u32; 4]> {
        let common = 0x400 | 10 << 5;
        let mut out = Vec::new();
        for i in 0..text.len().div_ceil(4) {
            let n = i % 4;
            out.push(group(pi, common | n as u16, 0xE0E0, pair(name, 2 * n)));
            let b = 2 << 12 | common | (flag as u16) << 4 | i as u16;
            out.push(group(pi, b, pair(text, 4 * i), pair(text, 4 * i + 2)));
        }
        out
    }

    /// Señal de FM demodulada con los grupos, el piloto y un tono de audio. `ppm`: error del reloj.
    fn mpx(groups: &[[u32; 4]], ppm: f64) -> Vec<f32> {
        let mut level = false;
        let levels: Vec<f32> = groups
            .iter()
            .flatten()
            .flat_map(|b| (0..26).rev().map(move |i| b >> i & 1 == 1))
            .map(|bit| {
                level ^= bit;
                if level { 1.0 } else { -1.0 }
            })
            .collect();
        let taps = pulse();
        let peak = taps.iter().fold(0.0f32, |a, x| a.max(x.abs()));
        let rate = RATE * (1.0 + ppm * 1e-6);
        let n = (levels.len() as f64 / BAUD * rate) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / rate;
                let bit = t * BAUD;
                let near = bit as usize;
                let base: f32 = (near.saturating_sub(2)..(near + 3).min(levels.len()))
                    .map(|k| {
                        let x = (bit - k as f64) * SPS as f64 + HALF as f64;
                        if x < 0.0 || x >= (2 * HALF) as f64 {
                            return 0.0;
                        }
                        let (j, f) = (x as usize, x.fract() as f32);
                        levels[k] * (taps[j] * (1.0 - f) + taps[j + 1] * f) / peak
                    })
                    .sum();
                let tone = |hz: f64| (2.0 * PI * hz * t).sin() as f32;
                0.4 * tone(1000.0) + 0.1 * tone(19_000.0) + 0.04 * base * tone(CARRIER)
            })
            .collect()
    }

    fn run(mpx: &[f32]) -> Rds {
        let mut rds = Rds::new(RATE);
        mpx.chunks(2000).for_each(|b| rds.process(b));
        rds
    }

    #[test]
    fn syndromes_and_correction() {
        let b = block(0xABCD, 1);
        assert_eq!(syndrome(b), OFFSETS[1]);
        assert_eq!(read(b, 1).map(|b| (b.data, b.clean)), Some((0xABCD, true)));
        for e in [1 << 25, 3 << 12, 1] {
            assert_eq!(
                read(b ^ e, 1).map(|b| (b.data, b.clean)),
                Some((0xABCD, false))
            );
        }
    }

    #[test]
    fn characters() {
        assert_eq!(CHARS.chars().count(), 127);
        assert_eq!(decode(b"Ma\x9Aana \x82 \xE0\xFE  \r basura"), "Mañana é Ãŧ");
    }

    #[test]
    fn reads_name_text_and_program() {
        for ppm in [0.0, 80.0, -80.0] {
            let one = station(
                0xE123,
                b"MITRE",
                b"Charly Garc\x84a - Demoliendo hoteles\r",
                true,
            );
            let sig = mpx(&one.repeat(3), ppm);
            let rds = run(&sig);
            assert_eq!(
                rds.station(),
                Some(&Station {
                    pi: 0xE123,
                    name: Some("MITRE".into()),
                    text: Some("Charly García - Demoliendo hoteles".into()),
                    program: 10,
                    traffic: true,
                    announcement: false,
                }),
                "{ppm} ppm"
            );
        }
    }

    #[test]
    fn text_without_end_mark_and_changes() {
        let mut data = StationData::default();
        let mut feed = |groups: Vec<[u32; 4]>| {
            for g in groups {
                data.group(&std::array::from_fn(|i| read(g[i], i)));
            }
            data.current.clone().unwrap()
        };
        let s = feed(station(7, b"RADIO UN", b"Primer tema", false).repeat(3));
        assert_eq!(s.text.as_deref(), Some("Primer tema"));
        // Sin avisar que cambia: nunca se mezclan los dos.
        for g in station(7, b"RADIO UN", b"Segundo tema largo", false).repeat(2) {
            let s = feed(vec![g]);
            assert!(
                ["Primer tema", "Segundo tema largo"].contains(&s.text.as_deref().unwrap()),
                "{s:?}"
            );
        }
        let s = feed(station(7, b"RADIO UN", b"Otro", false).repeat(3));
        assert_eq!(s.name.as_deref(), Some("RADIO UN"));
        // Otra radio: lo anterior se borra.
        let s = feed(station(9, b"OTRA", b"x", false).repeat(3));
        assert_eq!((s.pi, s.name), (9, None));
    }

    #[test]
    fn noise_does_not_invent_stations() {
        // Bits al azar por el equivalente a 4 horas de ruido.
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        let mut blocks = BlockSync::default();
        let mut data = StationData::default();
        for _ in 0..4 * 3600 * 1187 {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            if let Some(g) = blocks.push(s >> 40 & 1 == 1) {
                data.group(&g);
            }
        }
        assert_eq!(data.current, None);
    }

    #[test]
    fn station_goes_away_with_the_signal() {
        let mut rds = run(&mpx(&station(5, b"UNA", b"hola", true).repeat(12), 0.0));
        assert!(rds.station().is_some());
        let mut n = noise(3);
        for _ in 0..11 {
            let x: Vec<f32> = (0..RATE as usize).map(|_| 0.3 * n()).collect();
            rds.process(&x);
        }
        assert_eq!(rds.station(), None);
    }

    /// Pasa la señal por el receptor con ruido (`level` por componente) y dice qué parte de los
    /// últimos bloques llegó sin errores.
    fn receive(sig: &[f32], level: f32) -> (Rds, f32) {
        let mut n = noise(9);
        let mut phase = 0.0f32;
        let iq: Vec<Complex32> = sig
            .iter()
            .map(|x| {
                phase = (phase + 2.0 * PI as f32 * 75_000.0 / RATE as f32 * x) % 6.283_185_5;
                Complex32::from_polar(1.0, phase) + Complex32::new(n(), n()) * level
            })
            .collect();
        let mut chain = DemodChain::new(RATE, DemodParams::new(Mode::Wfm));
        let mut rds = Rds::new(chain.if_rate());
        let mut audio = Vec::new();
        for b in iq.chunks(4000) {
            chain.process(b, &mut audio);
            rds.process(chain.mpx());
        }
        let c = &rds.blocks.clean;
        let good = c.iter().filter(|x| **x).count() as f32 / c.len().max(1) as f32;
        (rds, good)
    }

    #[test]
    fn through_the_receiver_with_noise() {
        let sig = mpx(
            &station(0xE123, b"MITRE", b"Hola, buen dia\r", true).repeat(4),
            0.0,
        );
        // Unos 17 dB de señal a ruido.
        let (rds, good) = receive(&sig, 0.1);
        assert!(good > 0.8, "{good}");
        let s = rds.station().expect("radio");
        assert_eq!(s.name.as_deref(), Some("MITRE"));
        assert_eq!(s.text.as_deref(), Some("Hola, buen dia"));
    }

    #[test]
    #[ignore = "mide, no comprueba"]
    fn sensitivity() {
        let one = station(0xE123, b"MITRE", b"Hola, buen dia\r", true);
        let sig = mpx(&one.repeat(6), 0.0);
        for level in [0.08, 0.1, 0.12, 0.14, 0.17, 0.2, 0.25] {
            let (rds, good) = receive(&sig, level);
            let snr = -10.0 * (2.0 * level * level).log10();
            println!(
                "{snr:.1} dB: {good:.2} {:?}",
                rds.station().map(|s| &s.name)
            );
        }
    }

    #[test]
    #[ignore = "mide, no comprueba"]
    fn speed() {
        let mut n = noise(1);
        for rate in [1_024_000.0, 2_400_000.0] {
            let iq: Vec<Complex32> = (0..rate as usize)
                .map(|_| Complex32::new(n(), n()))
                .collect();
            let mut chain = DemodChain::new(rate, DemodParams::new(Mode::Wfm));
            let mut rds = Rds::new(chain.if_rate());
            let (mut audio, mut a, mut b) = (Vec::new(), 0.0, 0.0);
            for x in iq.chunks(20_480) {
                let t = std::time::Instant::now();
                chain.process(x, &mut audio);
                a += t.elapsed().as_secs_f64();
                let t = std::time::Instant::now();
                rds.process(chain.mpx());
                b += t.elapsed().as_secs_f64();
            }
            println!(
                "{rate}: receptor {:.0} %, RDS {:.0} %",
                a * 100.0,
                b * 100.0
            );
        }
    }

    /// `RDS_FILE`: FM demodulada en 16 bits a `RDS_RATE` (192000).
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let raw = std::fs::read(std::env::var("RDS_FILE").unwrap()).unwrap();
        let rate = std::env::var("RDS_RATE").map_or(192_000.0, |r| r.parse().unwrap());
        let x: Vec<f32> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
            .collect();
        let mut rds = Rds::new(rate);
        let mut last = None;
        for (i, b) in x.chunks(1920).enumerate() {
            rds.process(b);
            if rds.station() != last.as_ref() {
                last = rds.station().cloned();
                println!("{:.2} s {last:x?}", (i + 1) as f64 * 1920.0 / rate);
            }
        }
        println!("bloques: {:?}", rds.blocks.clean);
    }
}
