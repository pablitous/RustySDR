//! ADS-B (aviones, 1090 MHz): los mensajes en Modo S que trae [`rsdr_dsp::modes`], interpretados.
//!
//! Cada avión manda por separado su vuelo, su posición y su velocidad, así que se junta lo último
//! que se sabe de cada uno. La posición viene en dos mitades (CPR): con las dos se sabe dónde está,
//! y después alcanza con una.

use super::DigitalMode;
use super::iq::{IqMode, Tuning};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::Text;
use rsdr_core::protocol::Decoded;
use rsdr_dsp::modes::{MIN_RATE, ModeS, ModeSFrame};
use serde::Serialize;
use std::collections::HashMap;
use std::f64::consts::PI;

pub const FREQ: u64 = 1_090_000_000;
/// Sin noticias durante este tiempo, el avión se olvida (ms).
const FORGET: i64 = 5 * 60_000;
/// Cada cuánto se informa de un avión, como mucho (ms).
const EVERY: i64 = 1_000;
/// Las dos mitades de una posición tienen que llegar con menos que esto de diferencia (ms).
const PAIR: i64 = 10_000;

/// Lo que se sabe de un avión.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Aircraft {
    /// Dirección de 24 bits, en hexadecimal.
    pub icao: String,
    pub flight: Option<String>,
    /// Categoría: `A1` avión liviano a `A5` pesado, `A7` helicóptero, `B`… y `C`….
    pub category: Option<String>,
    pub altitude_ft: Option<i32>,
    pub on_ground: bool,
    pub speed_kn: Option<f64>,
    pub course: Option<f64>,
    /// Pies por minuto, para arriba o para abajo.
    pub climb_fpm: Option<i32>,
    pub squawk: Option<String>,
    /// Mensajes recibidos.
    pub messages: u32,
}

#[derive(Default)]
pub struct Track {
    pub info: Aircraft,
    pub position: Option<(f64, f64)>,
    placed: i64,
    /// Última mitad par y última impar: si es en tierra, latitud, longitud y hora.
    halves: [Option<(bool, f64, f64, i64)>; 2],
    level: f32,
    seen: i64,
    reported: i64,
    changed: bool,
}

pub struct Adsb {
    demod: ModeS,
    frames: Vec<ModeSFrame>,
    planes: Planes,
}

/// Los aviones que se oyen, por su dirección.
#[derive(Default)]
pub struct Planes(HashMap<u32, Track>);

impl Planes {
    /// Anota un mensaje de un avión, que `read` interpreta.
    pub fn take(&mut self, icao: u32, level: f32, now: i64, read: impl FnOnce(&mut Track)) {
        let t = self.0.entry(icao).or_default();
        if t.info.messages == 0 {
            t.info.icao = format!("{icao:06X}");
            t.changed = true;
        }
        t.info.messages += 1;
        t.level = level;
        t.seen = now;
        let before = (t.info.clone(), t.position);
        read(t);
        t.changed |= before != (t.info.clone(), t.position);
    }

    /// Informa de los que cambiaron, si ya se los oyó `least` veces.
    pub fn report(&mut self, mode: DigitalMode, least: u32, now: i64, out: &mut Vec<DspOutput>) {
        self.0.retain(|_, t| now - t.seen < FORGET);
        for t in self.0.values_mut() {
            if !t.changed || now - t.reported < EVERY || t.info.messages < least {
                continue;
            }
            t.changed = false;
            t.reported = now;
            let (lat, lon) = t.position.unzip();
            out.push(DspOutput::Decoded(Box::new(Decoded {
                mode: mode.name().into(),
                time: t.seen,
                db: Some((t.level * 10.0).round() / 10.0),
                freq: if mode == DigitalMode::Uat {
                    super::uat::FREQ
                } else {
                    FREQ
                },
                msg: t.info.flight.clone().unwrap_or_default(),
                callsign: Some(t.info.icao.clone()),
                lat,
                lon,
                adsb: serde_json::to_value(&t.info).ok(),
                ..Default::default()
            })));
        }
    }
}

/// Bits de `from` a `from + len`, contando desde 0.
pub fn bits(b: &[u8], from: usize, len: usize) -> u32 {
    (from..from + len).fold(0, |v, i| v << 1 | u32::from(b[i / 8] >> (7 - i % 8) & 1))
}

impl Adsb {
    pub fn new(t: Tuning) -> Result<Self, Text> {
        if t.center.abs_diff(FREQ) > 300_000 {
            return Err(rsdr_core::text!(
                "ADS-B se transmite en 1090 MHz: elegí un perfil con ese centro.",
                "ADS-B is transmitted on 1090 MHz: choose a profile with that center."
            ));
        }
        if (t.rate as f64) < MIN_RATE {
            return Err(rsdr_core::text!(
                "ADS-B necesita un perfil con un ancho de banda de 2 MHz o más (lo mejor es 2,4).",
                "ADS-B needs a profile with a bandwidth of 2 MHz or more (2.4 is best)."
            ));
        }
        Ok(Self {
            demod: ModeS::new(t.rate as f64),
            frames: Vec::new(),
            planes: Planes::default(),
        })
    }

    fn take(&mut self, f: &ModeSFrame, now: i64) {
        self.planes
            .take(f.icao, f.level, now, |t| t.read(&f.bytes, now));
    }
}

impl IqMode for Adsb {
    fn process(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<DspOutput>) {
        let mut frames = std::mem::take(&mut self.frames);
        self.demod.process(iq, &mut frames);
        for f in frames.drain(..) {
            self.take(&f, now);
        }
        self.frames = frames;
        // Un solo mensaje corto puede ser un error: se espera a que haya más.
        self.planes.report(DigitalMode::Adsb, 2, now, out);
    }
}

impl Track {
    fn read(&mut self, b: &[u8], now: i64) {
        match b[0] >> 3 {
            17 | 18 => self.extended(&b[4..11], now),
            0 | 4 | 16 | 20 => {
                if let Some(a) = altitude13(bits(b, 19, 13)) {
                    self.info.altitude_ft = Some(a);
                }
            }
            5 | 21 => self.info.squawk = Some(squawk(bits(b, 19, 13))),
            _ => {}
        }
    }

    /// Los 56 bits de un mensaje ADS-B.
    fn extended(&mut self, m: &[u8], now: i64) {
        let kind = bits(m, 0, 5);
        match kind {
            1..=4 => {
                const LETTERS: &[u8; 64] =
                    b"#ABCDEFGHIJKLMNOPQRSTUVWXYZ##### ###############0123456789######";
                let name: String = (0..8)
                    .map(|i| LETTERS[bits(m, 8 + 6 * i, 6) as usize] as char)
                    .collect();
                let name = name.trim();
                if !name.is_empty() && !name.contains('#') {
                    self.info.flight = Some(name.into());
                }
                let class = bits(m, 5, 3);
                if class > 0 {
                    let set = [' ', 'D', 'C', 'B', 'A'][kind as usize];
                    self.info.category = Some(format!("{set}{class}"));
                }
            }
            5..=8 => {
                self.info.on_ground = true;
                self.info.altitude_ft = None;
                self.info.climb_fpm = None;
                self.info.speed_kn = ground_speed(bits(m, 5, 7));
                if bits(m, 12, 1) == 1 {
                    self.info.course = Some(f64::from(bits(m, 13, 7)) * 360.0 / 128.0);
                }
                self.place(m, true, now);
            }
            9..=18 => {
                self.info.on_ground = false;
                if let Some(a) = altitude12(bits(m, 8, 12)) {
                    self.info.altitude_ft = Some(a);
                }
                self.place(m, false, now);
            }
            19 => self.velocity(m),
            28 if bits(m, 5, 3) == 1 => self.info.squawk = Some(squawk(bits(m, 11, 13))),
            _ => {}
        }
    }

    fn velocity(&mut self, m: &[u8]) {
        let kind = bits(m, 5, 3);
        // Las variantes 2 y 4 son para vuelos supersónicos.
        let unit = if kind.is_multiple_of(2) { 4.0 } else { 1.0 };
        let part = |sign: usize, from: usize| {
            let v = bits(m, from, 10);
            let one = if bits(m, sign, 1) == 1 { -1.0 } else { 1.0 };
            (v > 0).then(|| f64::from(v - 1) * unit * one)
        };
        match kind {
            1 | 2 => {
                if let (Some(east), Some(north)) = (part(13, 14), part(24, 25)) {
                    self.info.speed_kn = Some(east.hypot(north).round());
                    let course = east.atan2(north).to_degrees().rem_euclid(360.0);
                    self.info.course = Some((course * 10.0).round() / 10.0);
                }
            }
            3 | 4 => {
                // Sin GPS: rumbo de la brújula y velocidad respecto del aire.
                if bits(m, 13, 1) == 1 {
                    let course = f64::from(bits(m, 14, 10)) * 360.0 / 1024.0;
                    self.info.course = Some((course * 10.0).round() / 10.0);
                }
                let v = bits(m, 25, 10);
                if v > 0 {
                    self.info.speed_kn = Some(f64::from(v - 1) * unit);
                }
            }
            _ => return,
        }
        let climb = bits(m, 37, 9);
        if climb > 0 {
            let fpm = (climb as i32 - 1) * 64;
            self.info.climb_fpm = Some(if bits(m, 36, 1) == 1 { -fpm } else { fpm });
        }
    }

    fn place(&mut self, m: &[u8], ground: bool, now: i64) {
        let odd = bits(m, 21, 1) as usize;
        let part = |from| f64::from(bits(m, from, 17)) / 131_072.0;
        let half = (ground, part(22), part(39), now);
        self.halves[odd] = Some(half);
        let recent = self.position.filter(|_| now - self.placed < FORGET);
        let new = recent
            .map(|p| near(p, (half.1, half.2), odd == 1, ground))
            // Más de esto entre un mensaje y otro no puede ser: se perdió la cuenta.
            .filter(|&p| distance_km(p, recent.unwrap_or(p)) < 40.0)
            .or_else(|| match self.halves {
                [Some(a), Some(b)] if !a.0 && !b.0 && (a.3 - b.3).abs() < PAIR => {
                    whole((a.1, a.2), (b.1, b.2), odd == 1)
                }
                _ => None,
            });
        if let Some(p) = new {
            self.position = Some(p);
            self.placed = now;
        }
    }
}

/// Zonas de longitud que hay en una latitud.
fn zones(lat: f64) -> f64 {
    let lat = lat.abs();
    if lat < 1e-9 {
        return 59.0;
    }
    if lat > 87.0 {
        return 1.0;
    }
    let a = 1.0 - (PI / 30.0).cos();
    let b = (PI / 180.0 * lat).cos().powi(2);
    (2.0 * PI / (1.0 - a / b).acos()).floor()
}

/// Posición a partir de las dos mitades. `odd`: la última fue la impar.
fn whole(even: (f64, f64), odd_half: (f64, f64), odd: bool) -> Option<(f64, f64)> {
    let j = (59.0 * even.0 - 60.0 * odd_half.0 + 0.5).floor();
    let lat = |v: f64, n: f64| {
        let l = 360.0 / n * (j.rem_euclid(n) + v);
        if l >= 270.0 { l - 360.0 } else { l }
    };
    let (a, b) = (lat(even.0, 60.0), lat(odd_half.0, 59.0));
    // Si cambió de zona entre las dos, no sirven juntas.
    if zones(a) != zones(b) || a.abs() > 90.0 {
        return None;
    }
    let (lat, own) = if odd { (b, odd_half.1) } else { (a, even.1) };
    let n = zones(lat);
    let m = (even.1 * (n - 1.0) - odd_half.1 * n + 0.5).floor();
    let count = (n - if odd { 1.0 } else { 0.0 }).max(1.0);
    let lon = 360.0 / count * (m.rem_euclid(count) + own);
    Some((lat, if lon >= 180.0 { lon - 360.0 } else { lon }))
}

/// Posición a partir de una mitad y de otra posición cercana.
fn near(known: (f64, f64), half: (f64, f64), odd: bool, ground: bool) -> (f64, f64) {
    let turn = if ground { 90.0 } else { 360.0 };
    let odd = if odd { 1.0 } else { 0.0 };
    let closest = |known: f64, v: f64, size: f64| {
        let j = (known / size).floor() + (0.5 + known.rem_euclid(size) / size - v).floor();
        size * (j + v)
    };
    let lat = closest(known.0, half.0, turn / (60.0 - odd));
    let count = (zones(lat) - odd).max(1.0);
    let lon = closest(known.1, half.1, turn / count);
    (lat, (lon + 180.0).rem_euclid(360.0) - 180.0)
}

fn distance_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let north = (b.0 - a.0) * 111.2;
    let turn = (b.1 - a.1 + 180.0).rem_euclid(360.0) - 180.0;
    north.hypot(turn * 111.2 * a.0.to_radians().cos())
}

/// Altura en pies, en pasos de 25. Los transpondedores viejos usan otro código, que no se lee.
fn altitude12(v: u32) -> Option<i32> {
    (v & 0x10 != 0).then(|| ((v >> 5 << 4 | v & 15) as i32) * 25 - 1000)
}

/// Lo mismo, con un bit más en el medio que dice si está en metros.
fn altitude13(v: u32) -> Option<i32> {
    if v & 0x40 != 0 {
        return None;
    }
    altitude12(v >> 7 << 6 | v & 0x3F)
}

/// Código del transpondedor, de cuatro cifras.
fn squawk(v: u32) -> String {
    let digit = |places: [u32; 3]| {
        places
            .iter()
            .enumerate()
            .fold(0, |d, (i, p)| d | (v >> p & 1) << i)
    };
    // De menor a mayor: A1 A2 A4, B1 B2 B4, C1 C2 C4 y D1 D2 D4.
    let (a, b) = (digit([11, 9, 7]), digit([5, 3, 1]));
    let (c, d) = (digit([12, 10, 8]), digit([4, 2, 0]));
    format!("{a}{b}{c}{d}")
}

/// Velocidad en tierra (nudos), en una escala que se va abriendo.
fn ground_speed(v: u32) -> Option<f64> {
    let v = f64::from(v);
    Some(match v as u32 {
        1 => 0.0,
        2..=8 => 0.125 + (v - 2.0) * 0.125,
        9..=12 => 1.0 + (v - 9.0) * 0.25,
        13..=38 => 2.0 + (v - 13.0) * 0.5,
        39..=93 => 15.0 + (v - 39.0),
        94..=108 => 70.0 + (v - 94.0) * 2.0,
        109..=123 => 100.0 + (v - 109.0) * 5.0,
        124 => 175.0,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(hex: &str) -> ModeSFrame {
        let bytes = hex::decode(hex).unwrap();
        ModeSFrame {
            icao: u32::from_be_bytes([0, bytes[1], bytes[2], bytes[3]]),
            bytes,
            level: -10.0,
        }
    }

    fn plane() -> Adsb {
        Adsb::new(Tuning {
            center: FREQ,
            rate: 2_400_000,
            offset: 0.0,
        })
        .ok()
        .unwrap()
    }

    /// Los ejemplos resueltos del libro "The 1090 MHz Riddle", de Junzi Sun.
    #[test]
    fn book_examples() {
        let mut a = plane();
        a.take(&frame("8D4840D6202CC371C32CE0576098"), 0);
        let p = &a.planes.0[&0x4840D6].info;
        assert_eq!(p.flight.as_deref(), Some("KLM1023"));
        assert_eq!(p.icao, "4840D6");

        a.take(&frame("8D40621D58C386435CC412692AD6"), 0);
        assert_eq!(a.planes.0[&0x40621D].position, None);
        a.take(&frame("8D40621D58C382D690C8AC2863A7"), 1_000);
        let t = &a.planes.0[&0x40621D];
        let (lat, lon) = t.position.unwrap();
        assert!((lat - 52.2572).abs() < 1e-3 && (lon - 3.9194).abs() < 1e-3);
        assert_eq!(t.info.altitude_ft, Some(38_000));
        // Con una sola mitad y la posición anterior.
        let (lat, lon) = near(
            (52.258, 3.918),
            (93_000.0 / 131_072.0, 51_372.0 / 131_072.0),
            false,
            false,
        );
        assert!((lat - 52.2572).abs() < 1e-3 && (lon - 3.9194).abs() < 1e-3);

        a.take(&frame("8D485020994409940838175B284F"), 0);
        let p = &a.planes.0[&0x485020].info;
        assert_eq!((p.speed_kn, p.course), (Some(159.0), Some(182.9)));
        assert_eq!(p.climb_fpm, Some(-832));

        a.take(&frame("8DA05F219B06B6AF189400CBC33F"), 0);
        let p = &a.planes.0[&0xA05F21].info;
        assert_eq!((p.speed_kn, p.climb_fpm), (Some(375.0), Some(-2304)));
    }

    #[test]
    fn codes() {
        assert_eq!(altitude13(0x1718 & 0x1FFF), Some(36_000));
        assert_eq!(squawk(0b0_1010_1000_0000), "7000".to_string());
        assert_eq!(squawk(0x0808), "1200".to_string());
        assert_eq!(ground_speed(13), Some(2.0));
        assert_eq!(ground_speed(127), None);
    }

    #[test]
    fn the_southern_and_western_side() {
        // Ida y vuelta: se codifica una posición en Argentina y se la vuelve a leer.
        let want: (f64, f64) = (-34.8222, -58.5358);
        let half = |odd: f64| {
            let size = 360.0 / (60.0 - odd);
            let y = want.0.rem_euclid(size) / size;
            let lat = size * (y + (want.0 / size).floor());
            let size = 360.0 / (zones(lat) - odd).max(1.0);
            (y, want.1.rem_euclid(size) / size)
        };
        for odd in [false, true] {
            let (lat, lon) = whole(half(0.0), half(1.0), odd).unwrap();
            assert!((lat - want.0).abs() < 1e-4 && (lon - want.1).abs() < 1e-4);
        }
    }

    #[test]
    fn needs_the_right_band() {
        let t = |center, rate| {
            Adsb::new(Tuning {
                center,
                rate,
                offset: 0.0,
            })
            .is_ok()
        };
        assert!(t(FREQ, 2_400_000));
        assert!(!t(FREQ, 1_024_000) && !t(100_000_000, 2_400_000));
    }

    /// `MODES_FILE`: IQ de 8 bits a 2 MS/s (la de dump1090).
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let raw = std::fs::read(std::env::var("MODES_FILE").unwrap()).unwrap();
        let iq: Vec<Complex32> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| Complex32::new(f32::from(c[0]) - 127.5, f32::from(c[1]) - 127.5) / 127.5)
            .collect();
        let mut a = Adsb::new(Tuning {
            center: FREQ,
            rate: 2_000_000,
            offset: 0.0,
        })
        .ok()
        .unwrap();
        let mut out = Vec::new();
        for (i, c) in iq.chunks(20_000).enumerate() {
            a.process(c, 10 * i as i64, &mut out);
        }
        for t in a.planes.0.values() {
            println!("{:?} {:?}", t.info, t.position);
        }
    }
}
