//! Radiosondas: los globos meteorológicos que transmiten entre 400 y 406 MHz. Se reconocen solas la RS41 de
//! Vaisala ([`rs41`]), las DFM de Graw ([`dfm`]), la M10 y la M20 de Meteomodem ([`m10`]) y la MTS01 de Meteosis
//! ([`mts01`]).
//!
//! Los formatos se conocen por el trabajo de rs1729 (<https://github.com/rs1729/RS>) y de DF9DQ.

mod dfm;
mod m10;
mod mts01;
mod rs41;

use super::DigitalMode;
use super::fsk::{Discriminator, Finder, Signal, two_level};
use super::iq::{IqMode, Tuning};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::Text;
use rsdr_core::protocol::Decoded;
use rsdr_dsp::channel::Channel;
use serde::Serialize;
use std::collections::HashMap;

/// Sin noticias durante este tiempo, la sonda se olvida (ms).
const FORGET: i64 = 60 * 60_000;
/// Cada cuánto se informa de una sonda, como mucho (ms).
const EVERY: i64 = 700;
/// Lo más rápido que puede ir (m/s), y lo que puede equivocarse la posición (m).
const MAX_SPEED: f64 = 250.0;
const MAX_JUMP: f64 = 3_000.0;

/// Una trama con posición.
#[derive(Clone, Debug, Default, PartialEq)]
struct Fix {
    /// Modelo: `RS41-SGP`, `DFM17`…
    kind: String,
    serial: String,
    frame: Option<u32>,
    lat: f64,
    lon: f64,
    /// Metros.
    alt: f64,
    motion: Option<Motion>,
    temperature: Option<f64>,
    humidity: Option<f64>,
    pressure: Option<f64>,
    battery: Option<f64>,
    satellites: Option<u32>,
}

/// Velocidad horizontal (m/s), rumbo (grados) y velocidad vertical (m/s).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Motion {
    speed: f64,
    course: f64,
    climb: Option<f64>,
}

impl Motion {
    /// De las velocidades hacia el este, el norte y arriba.
    fn new(east: f64, north: f64, up: f64) -> Self {
        Self {
            speed: east.hypot(north),
            course: east.atan2(north).to_degrees().rem_euclid(360.0),
            climb: Some(up),
        }
    }
}

/// Lo que se muestra de una sonda.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
struct Info {
    kind: String,
    serial: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame: Option<u32>,
    altitude_m: f64,
    /// Lo más alto que llegó, desde que se la oye.
    max_altitude_m: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    speed_kmh: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    course: Option<f64>,
    /// Metros por segundo; negativo si baja.
    #[serde(skip_serializing_if = "Option::is_none")]
    climb_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature_c: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    humidity: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pressure_hpa: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    battery_v: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    satellites: Option<u32>,
    /// Tramas recibidas.
    messages: u32,
}

/// Una trama tal como llegó: los símbolos que siguen al sincronismo (−1 a +1).
struct Raw {
    symbols: Vec<f32>,
    /// Llegó con los tonos al revés.
    inverted: bool,
    /// Corrimiento de la frecuencia (Hz).
    center: f32,
}

/// Busca el sincronismo de un tipo de sonda y entrega lo que sigue.
struct Framer {
    signal: Signal,
    finder: Finder,
    /// Símbolos del sincronismo y de la trama.
    sync: usize,
    len: usize,
}

impl Framer {
    /// `unit`: desviación normal (Hz). `len`: símbolos de la trama más larga.
    fn new(rate: f64, baud: f64, sync: (u64, usize), unit: f32, len: usize) -> Self {
        Self {
            signal: Signal::two_level(rate, baud),
            finder: Finder::new(vec![two_level(sync.0, sync.1)], unit, 0.8),
            sync: sync.1,
            len,
        }
    }

    fn push(&mut self, hz: &[f32], mut each: impl FnMut(Raw)) {
        self.signal.push(hz);
        self.finder.search(&self.signal);
        let (sps, end) = (self.signal.sps, self.signal.end());
        while let Some(&s) = self.finder.found.front() {
            if end < s.at + (self.sync + self.len + 2) as f64 * sps {
                break;
            }
            self.finder.found.pop_front();
            each(Raw {
                symbols: self
                    .signal
                    .track(&s, s.at + self.sync as f64 * sps, self.len),
                inverted: s.inverted,
                center: s.center,
            });
        }
        let first = self.finder.found.front().map_or(self.finder.scan, |s| s.at);
        self.signal
            .drop_before(first - 2.0 * self.sync as f64 * sps);
    }
}

/// Un tipo de sonda: de los símbolos a los datos.
trait Reader: Send {
    fn read(&mut self, raw: &Raw) -> Option<Fix>;
}

struct Track {
    fix: Fix,
    max_altitude: f64,
    messages: u32,
    seen: i64,
    reported: i64,
    /// Una posición lejos de la anterior: si la próxima está cerca de esta, era buena.
    doubt: Option<(Fix, i64)>,
}

#[derive(Default)]
struct Tracker(HashMap<String, Track>);

/// Metros entre dos posiciones.
fn distance(a: &Fix, b: &Fix) -> f64 {
    let (dy, dx) = (
        b.lat - a.lat,
        (b.lon - a.lon + 540.0).rem_euclid(360.0) - 180.0,
    );
    let flat = dy.hypot(dx * a.lat.to_radians().cos()) * 111_195.0;
    flat.hypot(b.alt - a.alt)
}

fn possible(from: &Fix, to: &Fix, ms: i64) -> bool {
    distance(from, to) <= MAX_JUMP + MAX_SPEED * ms.max(0) as f64 / 1000.0
}

impl Tracker {
    fn take(&mut self, fix: Fix, freq: u64, level: f32, now: i64) -> Option<Decoded> {
        // Sin GPS, la M10 dice estar en el polo.
        if fix.satellites == Some(0)
            || fix.lat.abs() > 89.99
            || !(-180.0..=180.0).contains(&fix.lon)
            || !(-500.0..60_000.0).contains(&fix.alt)
            || (fix.lat == 0.0 && fix.lon == 0.0)
        {
            return None;
        }
        self.0.retain(|_, t| now - t.seen < FORGET);
        let t = self.0.entry(fix.serial.clone()).or_insert_with(|| Track {
            fix: fix.clone(),
            max_altitude: fix.alt,
            messages: 0,
            seen: now,
            reported: 0,
            doubt: None,
        });
        if !possible(&t.fix, &fix, now - t.seen) {
            let known = t.doubt.replace((fix.clone(), now));
            if !known.is_some_and(|(d, at)| possible(&d, &fix, now - at)) {
                return None;
            }
            // Era la primera la que estaba mal.
            t.max_altitude = fix.alt;
        }
        t.doubt = None;
        t.max_altitude = t.max_altitude.max(fix.alt);
        t.messages += 1;
        t.seen = now;
        t.fix = fix;
        if now - t.reported < EVERY {
            return None;
        }
        t.reported = now;
        let f = &t.fix;
        let round = |v: f64, by: f64| (v * by).round() / by;
        let info = Info {
            kind: f.kind.clone(),
            serial: f.serial.clone(),
            frame: f.frame,
            altitude_m: f.alt.round(),
            max_altitude_m: t.max_altitude.round(),
            speed_kmh: f.motion.map(|m| round(m.speed * 3.6, 10.0)),
            course: f.motion.map(|m| m.course.round()),
            climb_ms: f.motion.and_then(|m| m.climb).map(|v| round(v, 10.0)),
            temperature_c: f.temperature.map(|v| round(v, 10.0)),
            humidity: f.humidity.map(f64::round),
            pressure_hpa: f.pressure.map(|v| round(v, 10.0)),
            battery_v: f.battery.map(|v| round(v, 10.0)),
            satellites: f.satellites,
            messages: t.messages,
        };
        Some(Decoded {
            mode: DigitalMode::Sonde.name().into(),
            time: now,
            db: Some((level * 10.0).round() / 10.0),
            freq,
            msg: format!("{} · {} m", f.kind, info.altitude_m),
            callsign: Some(f.serial.clone()),
            lat: Some(round(f.lat, 1e5)),
            lon: Some(round(f.lon, 1e5)),
            sonde: serde_json::to_value(&info).ok(),
            ..Default::default()
        })
    }
}

/// Un tipo de sonda: cómo se encuentran sus tramas y cómo se leen.
type Kind = (Framer, Box<dyn Reader>);

pub struct Sonde {
    channel: Channel,
    /// Frecuencia sintonizada.
    freq: u64,
    /// Las que ocupan poco y las que ocupan mucho, cada grupo con su filtro.
    groups: Vec<(Discriminator, Vec<Kind>)>,
    tracker: Tracker,
    /// Potencia de la señal, promediada.
    power: f32,
    iq: Vec<Complex32>,
    work: Vec<Complex32>,
    hz: Vec<f32>,
}

impl Sonde {
    pub fn new(t: Tuning) -> Result<Self, Text> {
        let rate = t.rate as f64;
        if rate < 48_000.0 {
            return Err(rsdr_core::text!(
                "Este perfil recibe una banda demasiado angosta para las radiosondas (hacen falta 48 kHz).",
                "This profile receives too narrow a band for the radiosondes (48 kHz are needed)."
            ));
        }
        let channel = Channel::whole(rate, t.offset, 48_000.0);
        let low = channel.rate();
        let narrow: Vec<Kind> = vec![
            (rs41::framer(low), Box::new(rs41::Rs41::default())),
            (dfm::framer(low), Box::new(dfm::Dfm::default())),
            (mts01::framer(low), Box::new(mts01::Mts01)),
        ];
        let wide: Vec<Kind> = vec![(m10::framer(low), Box::new(m10::M10))];
        Ok(Self {
            channel,
            freq: (t.center as f64 + t.offset).max(0.0) as u64,
            groups: vec![
                (Discriminator::new(low, 5_500.0), narrow),
                (Discriminator::new(low, 11_000.0), wide),
            ],
            tracker: Tracker::default(),
            power: 0.0,
            iq: Vec::new(),
            work: Vec::new(),
            hz: Vec::new(),
        })
    }
}

impl IqMode for Sonde {
    fn process(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<DspOutput>) {
        self.iq.clear();
        self.channel.process(iq, &mut self.iq);
        if self.iq.is_empty() {
            return;
        }
        let power = self.iq.iter().map(|z| z.norm_sqr()).sum::<f32>() / self.iq.len() as f32;
        self.power += (power - self.power) * 0.1;
        let level = 10.0 * self.power.max(1e-12).log10();
        for (disc, readers) in &mut self.groups {
            self.work.clone_from(&self.iq);
            disc.process(&mut self.work, &mut self.hz);
            for (framer, reader) in readers {
                framer.push(&self.hz, |raw| {
                    let Some(fix) = reader.read(&raw) else { return };
                    // Redondeada: ninguna transmite entre medio.
                    let freq = self.freq as f64 + f64::from(raw.center);
                    let freq = (freq / 1000.0).round() as u64 * 1000;
                    if let Some(d) = self.tracker.take(fix, freq, level, now) {
                        out.push(DspOutput::Decoded(Box::new(d)));
                    }
                });
            }
        }
    }
}

/// Bytes con el bit más importante primero.
fn bytes_msb(bits: &[bool]) -> Vec<u8> {
    super::fec::to_bytes(bits)
}

/// Entero con signo, con el byte más importante primero.
fn be(b: &[u8]) -> i64 {
    let v = b.iter().fold(0i64, |v, &x| v << 8 | i64::from(x));
    let size = 8 * b.len() as u32;
    if v >> (size - 1) & 1 == 1 {
        v - (1i64 << size)
    } else {
        v
    }
}

/// Entero sin signo, con el byte menos importante primero.
fn le(b: &[u8]) -> u32 {
    b.iter().rev().fold(0, |v, &x| v << 8 | u32::from(x))
}

#[cfg(test)]
mod testing;
