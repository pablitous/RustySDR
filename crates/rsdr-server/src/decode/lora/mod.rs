//! LoRa: las redes de mensajes y de sensores que usan esa modulación. Se prueban a la vez todos los anchos y las
//! velocidades ([`phy`]), y por el código de red y el contenido se reconoce cuál es: APRS por LoRa, Meshtastic
//! ([`meshtastic`]), MeshCore ([`meshcore`]), MeshCom ([`meshcom`]), LoRaWAN ([`lorawan`]) o FANET ([`fanet`]).

mod fanet;
mod lorawan;
mod meshcom;
mod meshcore;
mod meshtastic;
mod phy;

use super::DigitalMode;
use super::aprs::{Aprs, Ax25};
use super::iq::{IqMode, Tuning};
use crate::dsp::DspOutput;
use hex::encode as hex;
use num_complex::Complex32;
use phy::{Demod, Frame};
use rsdr_core::Text;
use rsdr_core::protocol::Decoded;
use rsdr_dsp::channel::Channel;
use rsdr_dsp::fir::Decimator;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

/// Anchos de los canales, cada uno la mitad del anterior (Hz).
const WIDTHS: [u32; 4] = [500_000, 250_000, 125_000, 62_500];
/// En estas redes un mensaje lo repiten los que lo oyen: durante este tiempo (ms) se muestra una sola vez.
const REPEATS: i64 = 30_000;
/// Comienzo de un paquete de APRS por LoRa.
const APRS: &[u8] = &[0x3C, 0xFF, 0x01];

/// Nombres de los nodos, que los mandan cada varias horas: quedan aunque se cambie de modo.
static NAMES: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);
const MOST_NAMES: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    lat: f64,
    lon: f64,
}

impl Place {
    fn new(lat: f64, lon: f64) -> Option<Self> {
        let good = lat.abs() <= 90.0 && lon.abs() <= 180.0 && (lat, lon) != (0.0, 0.0);
        good.then_some(Self { lat, lon })
    }
}

/// Lo que se entiende de una trama.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
struct Info {
    /// Red: `aprs`, `meshtastic`, `meshcore`, `meshcom`, `lorawan`, `fanet`.
    net: &'static str,
    /// `text`, `position`, `node`, `telemetry`, `weather`, `encrypted`…
    kind: &'static str,
    /// Quién transmite, y su nombre si se conoce.
    id: Option<String>,
    name: Option<String>,
    short: Option<String>,
    /// A quién; nada si es para todos.
    to: Option<String>,
    to_name: Option<String>,
    /// Canal, o de quién es la red.
    channel: Option<String>,
    text: Option<String>,
    /// Qué es: repetidora, parapente…
    role: Option<&'static str>,
    /// Cuántas veces se repitió, y por dónde pasó.
    hops: Option<u8>,
    via: Option<String>,
    altitude_m: Option<f64>,
    speed_kmh: Option<f64>,
    course: Option<f64>,
    climb_ms: Option<f64>,
    satellites: Option<u32>,
    temperature_c: Option<f64>,
    humidity: Option<f64>,
    pressure_hpa: Option<f64>,
    wind_dir: Option<f64>,
    wind_kmh: Option<f64>,
    gust_kmh: Option<f64>,
    /// Por ciento.
    battery: Option<f64>,
    voltage: Option<f64>,
    /// LoRaWAN: número de mensaje, puerto y bytes.
    counter: Option<u32>,
    port: Option<u8>,
    size: Option<u32>,
    /// Cómo llegó: velocidad, ancho (Hz) y corrimiento de la frecuencia (Hz).
    sf: u8,
    bw: u32,
    offset_hz: f32,
    #[serde(skip)]
    symbol: Option<String>,
    #[serde(skip)]
    place: Option<Place>,
    /// Lo que tienen en común el mensaje y sus repeticiones.
    #[serde(skip)]
    key: String,
}

impl Info {
    /// Para la interfaz: solo lo que se sabe.
    fn details(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            o.retain(|_, v| !v.is_null());
        }
        v
    }
}

/// Hasta 32 bits, con el byte menos importante primero.
fn le(b: &[u8]) -> u32 {
    b.iter().rev().fold(0, |v, &x| v << 8 | u32::from(x))
}

/// En una línea y sin caracteres de control.
fn clean(s: &str) -> String {
    let line: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.trim().to_string()
}

fn read_aprs(frame: &[u8]) -> Option<(Info, Ax25, Aprs)> {
    let p = Ax25::from_tnc2(frame.strip_prefix(APRS)?)?;
    let a = Aprs::parse(&p);
    let info = Info {
        net: "aprs",
        kind: match a.kind {
            "message" | "bulletin" => "text",
            "object" | "item" => "position",
            "other" => "data",
            kind => kind,
        },
        id: Some(a.name.clone()),
        to: a.to.clone(),
        text: Some(clean(&a.comment)).filter(|t| !t.is_empty()),
        hops: Some(p.path.iter().filter(|p| p.ends_with('*')).count() as u8),
        via: (!p.path.is_empty()).then(|| p.path.join(" › ")),
        altitude_m: a.altitude_m,
        speed_kmh: a.speed_kmh,
        course: a.course.map(f64::from),
        temperature_c: a.weather.as_ref().and_then(|w| w.temp_c),
        humidity: a.weather.as_ref().and_then(|w| w.humidity).map(f64::from),
        pressure_hpa: a.weather.as_ref().and_then(|w| w.pressure_hpa),
        wind_dir: a.weather.as_ref().and_then(|w| w.wind_dir).map(f64::from),
        wind_kmh: a.weather.as_ref().and_then(|w| w.wind_kmh),
        gust_kmh: a.weather.as_ref().and_then(|w| w.gust_kmh),
        symbol: a.symbol.clone(),
        place: a.lat.zip(a.lon).and_then(|(lat, lon)| Place::new(lat, lon)),
        key: format!("{}{}", p.source, hex(&p.info)),
        ..Default::default()
    };
    Some((info, p, a))
}

/// Reconoce la red por el código y el contenido.
fn read(f: &Frame) -> Option<(Info, Option<(Ax25, Aprs)>)> {
    if f.data.starts_with(APRS) {
        return read_aprs(&f.data).map(|(i, p, a)| (i, Some((p, a))));
    }
    let info = match f.sync {
        0x12 => meshcore::read(&f.data),
        0x2B => meshcom::read(&f.data).or_else(|| meshtastic::read(&f.data)),
        0x34 => lorawan::read(&f.data),
        0xF1 => fanet::read(&f.data),
        _ => None,
    };
    info.map(|i| (i, None))
}

/// Las redes conocidas usan estos códigos; el resto se ignora.
#[derive(Default)]
struct Reader {
    recent: HashMap<String, i64>,
}

impl Reader {
    fn take(&mut self, f: &Frame, freq: u64, now: i64) -> Option<Decoded> {
        if !f.checked {
            return None;
        }
        let (mut info, aprs) = read(f)?;
        self.recent.retain(|_, t| now - *t < REPEATS);
        let key = format!("{}{}", info.net, info.key);
        if self.recent.insert(key, now).is_some() {
            return None;
        }
        {
            let mut names = NAMES.lock().expect("lock");
            let key = |id: &String| format!("{} {id}", info.net);
            let known =
                |id: &Option<String>| id.as_ref().and_then(|id| names.get(&key(id)).cloned());
            let (from, to) = (known(&info.id), known(&info.to));
            if let (Some(id), Some(name)) = (&info.id, &info.name)
                && info.kind == "node"
                && (names.len() < MOST_NAMES || from.is_some())
            {
                let key = key(id);
                names.insert(key, name.clone());
            }
            info.name = info.name.or(from);
            info.to_name = to;
        }
        let round = |v: Option<f64>| v.map(|v| (v * 10.0).round() / 10.0);
        for v in [
            &mut info.altitude_m,
            &mut info.speed_kmh,
            &mut info.climb_ms,
            &mut info.temperature_c,
            &mut info.humidity,
            &mut info.pressure_hpa,
            &mut info.wind_kmh,
            &mut info.gust_kmh,
        ] {
            *v = round(*v);
        }
        info.voltage = info.voltage.map(|v| (v * 100.0).round() / 100.0);
        (info.sf, info.bw, info.offset_hz) = (f.sf, f.bw, f.offset.round());
        let raw = aprs.as_ref().map(|(p, _)| p.raw());
        let degrees = |v: f64| (v * 1e6).round() / 1e6;
        Some(Decoded {
            mode: DigitalMode::Lora.name().into(),
            time: now,
            db: Some((f.snr * 10.0).round() / 10.0),
            freq,
            msg: match &info.text {
                Some(t) => format!("{} · {t}", info.net),
                None => format!("{} · {}", info.net, info.kind),
            },
            raw,
            callsign: info.id.clone().or_else(|| info.name.clone()),
            callee: info.to.clone(),
            lat: info.place.map(|p| degrees(p.lat)),
            lon: info.place.map(|p| degrees(p.lon)),
            symbol: info.symbol.clone(),
            aprs: aprs.map(|(p, a)| a.details(&p)),
            lora: Some(info.details()),
            ..Default::default()
        })
    }
}

/// Un ancho de canal, con un demodulador por cada velocidad.
struct Band {
    /// Lo saca del canal anterior, que es el doble de ancho.
    half: Decimator,
    demods: Vec<Demod>,
    low: Vec<Complex32>,
}

pub struct Lora {
    /// El canal más ancho que entra en el perfil.
    channel: Channel,
    wide: Vec<Complex32>,
    widest: Vec<Demod>,
    bands: Vec<Band>,
    freq: u64,
    reader: Reader,
    frames: Vec<Frame>,
}

impl Lora {
    pub fn new(t: Tuning) -> Result<Self, Text> {
        let rate = t.rate as f64;
        let mut widths = WIDTHS.into_iter().filter(|&w| 2.0 * f64::from(w) < rate);
        let demods = |width| (7..=12).map(|sf| Demod::new(sf, width)).collect();
        let Some(widest) = widths.next() else {
            return Err(rsdr_core::text!(
                "Este perfil recibe una banda demasiado angosta para LoRa (hacen falta más de 125 kHz).",
                "This profile receives too narrow a band for LoRa (more than 125 kHz are needed)."
            ));
        };
        let hz = f64::from(widest);
        Ok(Self {
            channel: Channel::new(rate, t.offset, 2.0 * hz, 0.6 * hz),
            wide: Vec::new(),
            widest: demods(widest),
            bands: widths
                .map(|width| Band {
                    half: Decimator::new(4.0 * f64::from(width), 2, 0.6 * f64::from(width)),
                    demods: demods(width),
                    low: Vec::new(),
                })
                .collect(),
            freq: (t.center as f64 + t.offset).max(0.0) as u64,
            reader: Reader::default(),
            frames: Vec::new(),
        })
    }
}

impl IqMode for Lora {
    fn process(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<DspOutput>) {
        self.wide.clear();
        self.channel.process(iq, &mut self.wide);
        for d in &mut self.widest {
            d.push(&self.wide, &mut self.frames);
        }
        let mut from = &self.wide;
        for b in &mut self.bands {
            b.low.clear();
            b.half.process(from, &mut b.low);
            for d in &mut b.demods {
                d.push(&b.low, &mut self.frames);
            }
            from = &b.low;
        }
        for f in self.frames.drain(..) {
            tracing::debug!(
                sf = f.sf,
                bw = f.bw,
                sync = f.sync,
                cr = f.cr,
                "LoRa: {}",
                hex(&f.data)
            );
            if let Some(d) = self.reader.take(&f, self.freq, now) {
                out.push(DspOutput::Decoded(Box::new(d)));
            }
        }
    }
}

#[cfg(test)]
mod testing {
    pub fn bytes(hex: &str) -> Vec<u8> {
        hex.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(rate: u64, iq: &[Complex32]) -> Vec<Decoded> {
        let mut lora = Lora::new(Tuning {
            center: 433_900_000,
            rate,
            offset: -125_000.0,
        })
        .unwrap();
        let mut out = Vec::new();
        iq.chunks(16_384)
            .for_each(|c| lora.process(c, 1_000, &mut out));
        out.into_iter()
            .filter_map(|o| match o {
                DspOutput::Decoded(d) => Some(*d),
                _ => None,
            })
            .collect()
    }

    /// Tres redes en el mismo canal, cada una con su ancho y su velocidad; la primera, repetida.
    #[test]
    fn tells_the_networks_apart() {
        let rate = 1_024_000;
        let aprs = [
            APRS,
            b"LU1ABC-7>APLT00,WIDE1-1:!3436.00S/05822.50W>090/036Hola".as_slice(),
        ]
        .concat();
        let mesh = meshtastic::testing::frame(0xA1B2_C3D4, 77, 1, b"Hola");
        let fanet = b"\x02\x07\x01\x00Juan";
        let mut iq = Vec::new();
        for (sf, bw, sync, data) in [
            (10, 125_000, 0x12, &aprs[..]),
            (9, 250_000, 0x2B, &mesh[..]),
            (10, 125_000, 0x12, &aprs[..]),
            (7, 250_000, 0xF1, &fanet[..]),
        ] {
            iq.extend(phy::testing::modulate(
                sf,
                bw,
                1,
                sync,
                data,
                rate as f64,
                -124_000.0,
                5.0,
            ));
            iq.extend(vec![Complex32::default(); 50_000]);
        }
        let mut noise = crate::decode::text::testing::noise(0.5);
        iq.iter_mut()
            .for_each(|z| *z += Complex32::new(noise(), noise()));
        let mut got = heard(rate, &iq);
        got.sort_by_key(|d| d.callsign.clone());
        let brief: Vec<_> = got
            .iter()
            .map(|d| (d.callsign.as_deref().unwrap(), d.msg.as_str(), d.freq))
            .collect();
        assert_eq!(
            brief,
            [
                ("!a1b2c3d4", "meshtastic · Hola", 433_775_000),
                ("07:0001", "fanet · node", 433_775_000),
                ("LU1ABC-7", "aprs · Hola", 433_775_000),
            ]
        );
        let a = &got[2];
        assert_eq!((a.lat, a.symbol.as_deref()), (Some(-34.6), Some("/>")));
        assert!(
            a.raw
                .as_ref()
                .unwrap()
                .starts_with(b"LU1ABC-7>APLT00,WIDE1-1:!")
        );
        assert_eq!(a.lora.as_ref().unwrap()["speed_kmh"], 66.7);
    }

    /// El nombre de un nodo llega aparte, y después aparece en sus mensajes.
    #[test]
    fn remembers_names() {
        let mut r = Reader::default();
        let mut take = |id: u32, port, data: &[u8]| {
            let f = Frame {
                sf: 11,
                bw: 250_000,
                sync: 0x2B,
                cr: 1,
                checked: true,
                data: meshtastic::testing::frame(0x0BAD_CAFE, id, port, data),
                offset: 0.0,
                snr: -3.0,
            };
            r.take(&f, 919_875_000, 5_000).map(|d| d.lora.unwrap())
        };
        assert_eq!(take(1, 1, b"uno").unwrap().get("name"), None);
        assert!(take(1, 1, b"uno").is_none());
        take(2, 4, b"\x12\x05Cerro").unwrap();
        assert_eq!(take(3, 1, b"dos").unwrap()["name"], "Cerro");
    }
}
