//! Plan de bandas y bookmarks de OpenWebRX+ (ver `data/openwebrxplus`), según la región ITU
//! donde está el receptor.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

macro_rules! data {
    ($($f:literal),*) => { &[$(include_str!(concat!("../data/openwebrxplus/", $f))),*] };
}

/// Planes de bandas: general y regiones 1 a 3.
const BANDS: &[&str] = data![
    "bands.json",
    "bands-r1.json",
    "bands-r2.json",
    "bands-r3.json"
];
const BOOKMARKS: &[&str] = data![
    "aviation.json",
    "cb.json",
    "marine.json",
    "misc.json",
    "vhf-marine.json",
    "wfax.json"
];
/// Bookmarks propios de cada región; pisan a los generales de la misma frecuencia.
const REGIONAL: [&[&str]; 4] = [
    &[],
    data!["r1/lpd.json", "r1/pmr.json"],
    data!["r2/aar.json", "r2/gmrs.json", "r2/murs.json"],
    data!["r3/pmr.json"],
];

#[derive(Deserialize)]
struct RawBand {
    name: String,
    lower_bound: u64,
    upper_bound: u64,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    frequencies: BTreeMap<String, OneOrMany>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    Many(Vec<Dial>),
    One(Dial),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Dial {
    Hz(u64),
    Full {
        frequency: u64,
        underlying: Option<String>,
    },
}

#[derive(Deserialize)]
struct RawBookmark {
    name: String,
    frequency: u64,
    modulation: String,
    underlying: Option<String>,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Serialize)]
pub struct Band {
    pub name: String,
    pub low_hz: u64,
    pub high_hz: u64,
    /// `hamradio`, `broadcast`, `public` o `service`.
    pub tag: String,
}

#[derive(Debug, Serialize)]
pub struct Mark {
    pub name: String,
    pub freq_hz: u64,
    /// Modo original (puede ser uno que RustySDR no decodifica, como `hfdl`).
    pub signal: String,
    /// Modo de RustySDR con el que se sintoniza.
    pub mode: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Frecuencia de trabajo de un modo digital en el plan de bandas.
    pub dial: bool,
}

#[derive(Debug, Serialize)]
pub struct Bandplan {
    /// Región ITU (1 a 3), o 0 si no se conoce la ubicación.
    pub region: usize,
    pub bands: Vec<Band>,
    /// Ordenados por frecuencia.
    pub marks: Vec<Mark>,
}

/// Modo de RustySDR para escuchar una señal: el mismo si existe, o el analógico que corresponde.
fn listen_mode(signal: &str, underlying: Option<&str>, freq: u64) -> String {
    if signal == "sstv" {
        return match underlying {
            Some("lsb") => "sstvlsb",
            None if freq > 30_000_000 => "sstvfm",
            _ => "sstv",
        }
        .into();
    }
    // Los que OpenWebRX+ llama de otra manera.
    let signal = match signal {
        "meteor-lrpt" => "meteor",
        "page" => "pocsag",
        "lora-aprs" => "lora",
        s => s,
    };
    if let Ok(m) = signal.parse::<crate::decode::ListenMode>() {
        return m.name().into();
    }
    if let Some(u) = underlying {
        return u.into();
    }
    // En HF van sobre USB; el resto es FM angosta (o datos que solo se ven en la cascada).
    if freq < 30_000_000 { "usb" } else { "nfm" }.into()
}

/// Dónde está la señal. OpenWebRX+ anota estos modos con la frecuencia de dial de USB, 1 kHz por
/// debajo del centro de la señal, que es lo que sintoniza RustySDR.
fn signal_freq(signal: &str, freq: u64) -> u64 {
    match signal {
        "rtty450" | "sitorb" => freq + 1000,
        _ => freq,
    }
}

/// Nombre corto de un modo digital para la etiqueta.
fn dial_label(signal: &str) -> String {
    match signal {
        "packet" => "APRS".into(),
        "cwskimmer" => "CW".into(),
        "lora-aprs" => "LoRa APRS".into(),
        s => s.to_uppercase(),
    }
}

pub fn load(region: usize) -> Bandplan {
    let raw: Vec<RawBand> = parse(BANDS[region]);
    let mut marks = Vec::new();
    let mut bands = Vec::new();
    for b in raw {
        for (signal, dials) in b.frequencies {
            let dials = match dials {
                OneOrMany::Many(v) => v,
                OneOrMany::One(d) => vec![d],
            };
            for d in dials {
                let (freq_hz, underlying) = match d {
                    Dial::Hz(f) => (f, None),
                    Dial::Full {
                        frequency,
                        underlying,
                    } => (frequency, underlying),
                };
                // Igual que OpenWebRX: se descartan las que quedan fuera de su banda.
                if !(b.lower_bound..=b.upper_bound).contains(&freq_hz) {
                    continue;
                }
                marks.push(Mark {
                    name: dial_label(&signal),
                    freq_hz: signal_freq(&signal, freq_hz),
                    mode: listen_mode(&signal, underlying.as_deref(), freq_hz),
                    signal: signal.clone(),
                    description: String::new(),
                    dial: true,
                });
            }
        }
        bands.push(Band {
            name: b.name,
            low_hz: b.lower_bound,
            high_hz: b.upper_bound,
            tag: b.tags.into_iter().next().unwrap_or_default(),
        });
    }
    let mut by_freq = BTreeMap::new();
    for file in BOOKMARKS.iter().chain(REGIONAL[region]) {
        for b in parse::<RawBookmark>(file) {
            by_freq.insert(b.frequency, b);
        }
    }
    marks.extend(by_freq.into_values().map(|b| Mark {
        mode: listen_mode(&b.modulation, b.underlying.as_deref(), b.frequency),
        name: b.name,
        freq_hz: signal_freq(&b.modulation, b.frequency),
        signal: b.modulation,
        description: b.description,
        dial: false,
    }));
    marks.sort_by_key(|m| m.freq_hz);
    Bandplan {
        region,
        bands,
        marks,
    }
}

/// Los datos van dentro del programa: si no se pueden leer es un error de compilación nuestro,
/// y lo detectan los tests.
fn parse<T: serde::de::DeserializeOwned>(json: &str) -> Vec<T> {
    // Pasa por `Value` porque hay archivos con claves repetidas: vale la última, como en OpenWebRX.
    serde_json::from_str::<serde_json::Value>(json)
        .and_then(serde_json::from_value)
        .expect("datos de OpenWebRX+ válidos")
}

/// Región ITU aproximada de una ubicación (cerca de los límites en Asia puede errar).
pub fn itu_region(lat: f64, lon: f64) -> usize {
    // Límite oeste de la región 2 (Pacífico) y este (Atlántico, línea B).
    let west = if lat < 10.0 { -120.0 } else { -170.0 };
    if lon > west && lon < atlantic_limit(lat) {
        return 2;
    }
    // Límite este de la región 1: incluye Medio Oriente (menos Irán), Rusia y Asia central.
    let east = match lat {
        l if l > 50.0 => 180.0,
        l if l > 40.0 => 80.0,
        l if l > 30.0 => 46.0,
        _ => 60.0,
    };
    let west_of_pacific = lon <= west;
    if !west_of_pacific && lon < east { 1 } else { 3 }
}

/// Longitud de la línea B de la ITU a una latitud dada, por tramos rectos sobre el mapa.
fn atlantic_limit(lat: f64) -> f64 {
    // (latitud, longitud), de norte a sur; entre Groenlandia e Islandia, arco de círculo máximo.
    const LINE: [(f64, f64); 5] = [
        (72.0, -10.0),
        (66.0, -27.0),
        (55.0, -40.0),
        (40.0, -50.0),
        (-10.0, -20.0),
    ];
    if lat >= LINE[0].0 {
        return LINE[0].1;
    }
    LINE.windows(2)
        .find(|w| lat >= w[1].0)
        .map(|w| {
            let ((la, lo), (lb, lp)) = (w[0], w[1]);
            lo + (lp - lo) * (la - lat) / (la - lb)
        })
        .unwrap_or(-20.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions() {
        for (place, lat, lon, want) in [
            ("Puerto Madryn", -42.8, -65.0, 2),
            ("Nueva York", 40.7, -74.0, 2),
            ("Honolulu", 21.3, -157.9, 2),
            ("Nuuk", 64.2, -51.7, 2),
            ("Reikiavik", 64.1, -21.9, 1),
            ("Azores", 37.7, -25.7, 1),
            ("Madrid", 40.4, -3.7, 1),
            ("Ciudad del Cabo", -33.9, 18.4, 1),
            ("Novosibirsk", 55.0, 82.9, 1),
            ("Tokio", 35.7, 139.7, 3),
            ("Sídney", -33.9, 151.2, 3),
            ("Tahití", -17.5, -149.6, 3),
        ] {
            assert_eq!(itu_region(lat, lon), want, "{place}");
        }
    }

    #[test]
    fn every_region_loads_with_usable_modes() {
        for region in 0..=3 {
            let p = load(region);
            assert!(p.bands.len() > 30 && p.marks.len() > 300, "región {region}");
            assert!(p.marks.is_sorted_by_key(|m| m.freq_hz));
            for m in &p.marks {
                assert!(m.mode.parse::<crate::decode::ListenMode>().is_ok(), "{m:?}");
            }
        }
    }

    #[test]
    fn text_modes_point_at_the_signal() {
        let p = load(2);
        for (name, freq, mode) in [
            ("NAVTEX", 518_000, "navtex"),
            ("MSI", 4_210_000, "navtex"),
            ("DDK9", 10_100_800, "rtty450"),
            ("CW", 7_010_000, "cwskimmer"),
            ("METEOR-LRPT", 137_900_000, "meteor"),
        ] {
            let found = p
                .marks
                .iter()
                .any(|m| m.name == name && m.freq_hz == freq && m.mode == mode);
            assert!(found, "{name} en {freq}");
        }
    }

    #[test]
    fn region_2_has_40m() {
        let p = load(2);
        let b = p.bands.iter().find(|b| b.name == "40m").unwrap();
        assert_eq!((b.low_hz, b.high_hz), (7_000_000, 7_300_000));
        let find = |name: &str, f: u64| p.marks.iter().find(|m| m.name == name && m.freq_hz == f);
        assert_eq!(find("FT8", 7_074_000).unwrap().mode, "ft8");
        assert_eq!(find("SSTV", 7_171_000).unwrap().mode, "sstvlsb");
        assert!(p.marks.iter().any(|m| m.name == "GMRS1"));
    }
}
