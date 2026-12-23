//! Estaciones decodificadas con locator, para el mapa.
//!
//! Se guarda el último spot de cada indicativo por modo y banda durante `map_hours` horas,
//! en memoria y en `spots.jsonl` (junto a `config.toml`), una línea JSON por spot. Al arrancar
//! se lee el archivo, se descartan los viejos y se reescribe compacto. Los aviones (ADS-B) quedan
//! solo en memoria y unos minutos: después ya están en otro lado.

use super::{band, locator};
use rsdr_core::protocol::Decoded;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub callsign: String,
    pub locator: String,
    pub lat: f64,
    pub lon: f64,
    pub mode: String,
    #[serde(default)]
    pub band: Option<String>,
    pub freq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db: Option<f32>,
    pub msg: String,
    /// Símbolo APRS (las estaciones APRS traen posición exacta, no solo el cuadro).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Datos de un barco AIS para armar su descripción (ver `ais_info`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ais: Option<serde_json::Value>,
    /// Datos de un avión: categoría, altura, código… (el indicativo es su dirección ICAO).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adsb: Option<serde_json::Value>,
    /// Datos de una radiosonda: modelo, altura, temperatura… (el indicativo es su número de serie).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sonde: Option<serde_json::Value>,
    /// Datos de una estación de LoRa: red, nombre, altura, batería…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lora: Option<serde_json::Value>,
    /// Nombre de un barco (el indicativo es el MMSI), o vuelo de un avión.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Rumbo (grados) y velocidad (km/h), si se mueve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub course: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_kmh: Option<f64>,
    /// ms desde 1970 (UTC).
    pub time: i64,
    #[serde(default)]
    pub receiver: String,
}

/// Un mensaje decodificado y el receptor que lo oyó.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub decoded: Decoded,
    pub receiver: String,
}

/// Dos oyentes en la misma frecuencia decodifican lo mismo, con poca diferencia de hora (ms).
const SAME: i64 = 5_000;

/// Cuánto queda un avión en el mapa, y cada cuánto se informa que se movió (ms).
const PLANE_KEEP: i64 = 10 * 60_000;
const PLANE_EVERY: i64 = 3_000;
/// Cada cuánto se informa dónde está una radiosonda, que manda una posición por segundo (ms).
const SONDE_EVERY: i64 = 5_000;

type Key = (String, String, Option<String>);

pub struct SpotStore {
    path: Option<PathBuf>,
    keep_ms: Mutex<i64>,
    spots: Mutex<HashMap<Key, Spot>>,
    file: Mutex<Option<std::fs::File>>,
    events: broadcast::Sender<Spot>,
    /// Todo lo decodificado, tenga o no posición, para los reportes.
    heard: broadcast::Sender<Arc<Heard>>,
    /// Hora de cada mensaje reciente, para pasarlo una sola vez.
    recent: Mutex<HashMap<u64, i64>>,
}

impl SpotStore {
    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path.with_file_name("spots.jsonl")
    }

    pub fn open(path: Option<PathBuf>, hours: u32) -> Self {
        let keep_ms = hours as i64 * 3_600_000;
        let cutoff = super::wsjt::now_ms() - keep_ms;
        let mut spots = HashMap::new();
        if let Some(p) = &path
            && let Ok(text) = std::fs::read_to_string(p)
        {
            for line in text.lines() {
                if let Ok(s) = serde_json::from_str::<Spot>(line)
                    && s.time >= cutoff
                {
                    insert(&mut spots, s);
                }
            }
        }
        let store = Self {
            path,
            keep_ms: Mutex::new(keep_ms),
            spots: Mutex::new(spots),
            file: Mutex::new(None),
            events: broadcast::channel(256).0,
            heard: broadcast::channel(1024).0,
            recent: Mutex::default(),
        };
        store.compact();
        store
    }

    pub fn set_hours(&self, hours: u32) {
        *self.keep_ms.lock().unwrap() = hours as i64 * 3_600_000;
    }

    /// Reescribe el archivo solo con los spots vigentes.
    fn compact(&self) {
        let Some(path) = &self.path else { return };
        let mut text = String::new();
        for s in self.snapshot().iter().filter(|s| s.adsb.is_none()) {
            text.push_str(&serde_json::to_string(s).expect("serializable"));
            text.push('\n');
        }
        if let Err(e) = crate::auth::write_private(path, text.as_bytes()) {
            tracing::warn!("no se pudo escribir {}: {e}", path.display());
        }
        *self.file.lock().unwrap() = None;
    }

    /// Todos los mensajes decodificados desde ahora, cada uno una vez.
    pub fn heard(&self) -> broadcast::Receiver<Arc<Heard>> {
        self.heard.subscribe()
    }

    #[cfg(test)]
    pub fn listening(&self) -> usize {
        self.heard.receiver_count()
    }

    fn tell(&self, d: &Decoded, receiver: &str) {
        if self.heard.receiver_count() == 0 {
            return;
        }
        let mut h = DefaultHasher::new();
        (&d.mode, band::name(d.freq), &d.callsign, &d.callee, &d.msg).hash(&mut h);
        {
            let mut recent = self.recent.lock().unwrap();
            if recent.len() > 4_096 {
                recent.retain(|_, t| (d.time - *t).abs() < SAME);
            }
            let last = recent.insert(h.finish(), d.time);
            if last.is_some_and(|t| (d.time - t).abs() < SAME) {
                recent.insert(h.finish(), last.expect("había una hora"));
                return;
            }
        }
        let _ = self.heard.send(Arc::new(Heard {
            decoded: d.clone(),
            receiver: receiver.to_string(),
        }));
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Spot> {
        self.events.subscribe()
    }

    /// Spots vigentes, del más viejo al más nuevo.
    pub fn snapshot(&self) -> Vec<Spot> {
        let keep = *self.keep_ms.lock().unwrap();
        let mut spots = self.spots.lock().unwrap();
        forget(&mut spots, keep);
        let mut v: Vec<Spot> = spots.values().cloned().collect();
        v.sort_by_key(|s| s.time);
        v
    }

    /// Registra un mensaje decodificado si trae posición o locator. Devuelve el spot si es nuevo
    /// (dos oyentes en la misma frecuencia decodifican lo mismo: se cuenta una vez).
    pub fn add(&self, d: &Decoded, receiver: &str) -> Option<Spot> {
        self.tell(d, receiver);
        let callsign = d.callsign.clone()?;
        let (loc, lat, lon) = match (d.lat, d.lon, &d.locator) {
            (Some(lat), Some(lon), _) => (locator::from_lat_lon(lat, lon), lat, lon),
            (_, _, Some(loc)) => {
                let (lat, lon) = locator::to_lat_lon(loc)?;
                (loc.clone(), lat, lon)
            }
            _ => return None,
        };
        let spot = Spot {
            callsign,
            locator: loc,
            lat,
            lon,
            mode: d.mode.clone(),
            band: band::name(d.freq).map(String::from),
            freq: d.freq,
            db: d.db,
            msg: d.msg.clone(),
            symbol: d.symbol.clone(),
            comment: comment(d),
            ais: ais_info(d),
            adsb: d.adsb.clone(),
            sonde: d.sonde.clone(),
            lora: d.lora.clone(),
            name: d
                .ais
                .as_ref()
                .and_then(|a| a["name"].as_str())
                .or_else(|| d.adsb.as_ref()?["flight"].as_str())
                .or_else(|| d.lora.as_ref()?["name"].as_str())
                .map(String::from),
            course: d
                .aprs
                .as_ref()
                .or(d.ais.as_ref())
                .or(d.adsb.as_ref())
                .or(d.sonde.as_ref())
                .or(d.lora.as_ref())
                .and_then(|a| a["course"].as_f64()),
            speed_kmh: d
                .aprs
                .as_ref()
                .or(d.sonde.as_ref())
                .or(d.lora.as_ref())
                .and_then(|a| a["speed_kmh"].as_f64())
                .or_else(|| {
                    d.ais
                        .as_ref()
                        .or(d.adsb.as_ref())
                        .and_then(|a| a["speed_kn"].as_f64())
                        .map(|kn| kn * 1.852)
                }),
            time: d.time,
            receiver: receiver.to_string(),
        };
        {
            let mut spots = self.spots.lock().unwrap();
            let key = key(&spot);
            let every = if spot.adsb.is_some() {
                PLANE_EVERY
            } else if spot.sonde.is_some() {
                SONDE_EVERY
            } else {
                10_000
            };
            if spots.get(&key).is_some_and(|s| {
                // En el mensaje de una sonda va la altura, que cambia siempre.
                let same = s.msg == spot.msg || spot.sonde.is_some();
                s.time >= spot.time || (same && spot.time - s.time < every)
            }) {
                return None;
            }
            spots.insert(key, spot.clone());
            // Cada tanto se descartan los viejos.
            if spots.len().is_multiple_of(512) {
                forget(&mut spots, *self.keep_ms.lock().unwrap());
            }
        }
        if spot.adsb.is_none() {
            self.append(&spot);
        }
        let _ = self.events.send(spot.clone());
        Some(spot)
    }

    fn append(&self, spot: &Spot) {
        let Some(path) = &self.path else { return };
        let mut file = self.file.lock().unwrap();
        if file.is_none() {
            *file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| tracing::warn!("no se pudo abrir {}: {e}", path.display()))
                .ok();
        }
        if let Some(f) = file.as_mut() {
            let line = serde_json::to_string(spot).expect("serializable");
            if writeln!(f, "{line}").is_err() {
                *file = None;
            }
        }
    }
}

/// Comentario para el mapa: el de APRS. Los barcos no llevan texto: la interfaz arma el suyo, en
/// su idioma, con los datos de `ais`.
fn comment(d: &Decoded) -> Option<String> {
    d.aprs
        .as_ref()?
        .get("comment")?
        .as_str()
        .filter(|c| !c.is_empty())
        .map(String::from)
}

/// Lo que el mapa muestra de un barco: qué es, tipo, estado y destino (códigos, no texto).
fn ais_info(d: &Decoded) -> Option<serde_json::Value> {
    let a = d.ais.as_ref()?;
    Some(serde_json::json!({
        "kind": a["kind"],
        "ship_type": a["ship_type"],
        "status": a["status"],
        "heading": a["heading"],
        "destination": a["destination"],
    }))
}

/// Saca los que ya tienen más de `keep` ms.
fn forget(spots: &mut HashMap<Key, Spot>, keep: i64) {
    let now = super::wsjt::now_ms();
    spots.retain(|_, s| {
        let keep = if s.adsb.is_some() {
            keep.min(PLANE_KEEP)
        } else {
            keep
        };
        now - s.time <= keep
    });
}

fn key(s: &Spot) -> Key {
    (s.callsign.clone(), s.mode.clone(), s.band.clone())
}

fn insert(map: &mut HashMap<Key, Spot>, s: Spot) {
    let k = key(&s);
    if map.get(&k).is_none_or(|old| old.time < s.time) {
        map.insert(k, s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(call: &str, time: i64) -> Decoded {
        Decoded {
            mode: "ft8".into(),
            time,
            db: Some(-10.0),
            dt: Some(0.1),
            freq: 14_075_500,
            msg: format!("CQ {call} GF05"),
            callsign: Some(call.into()),
            locator: Some("GF05".into()),
            ..Default::default()
        }
    }

    #[test]
    fn planes_move_and_are_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spots.jsonl");
        let now = super::super::wsjt::now_ms();
        let store = SpotStore::open(Some(path.clone()), 24);
        let plane = |ago: i64| Decoded {
            mode: "adsb".into(),
            time: now - ago,
            freq: 1_090_000_000,
            callsign: Some("E06545".into()),
            lat: Some(-34.8),
            lon: Some(-58.5),
            adsb: Some(serde_json::json!({
                "flight": "ARG1303", "speed_kn": 100.0, "course": 90.0
            })),
            ..Default::default()
        };
        let spot = store.add(&plane(9_000), "rtl").unwrap();
        assert_eq!(spot.name.as_deref(), Some("ARG1303"));
        assert!((spot.speed_kmh.unwrap() - 185.2).abs() < 1e-6);
        assert_eq!(spot.course, Some(90.0));
        assert_eq!(spot.band.as_deref(), Some("1090 MHz"));
        assert!(store.add(&plane(8_000), "rtl").is_none(), "muy seguido");
        assert!(store.add(&plane(5_000), "rtl").is_some());
        assert_eq!(store.snapshot().len(), 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        let store = SpotStore::open(None, 24);
        store.add(&plane(PLANE_KEEP + 1_000), "rtl");
        assert!(store.snapshot().is_empty());
    }

    #[test]
    fn keeps_latest_per_station_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spots.jsonl");
        let now = super::super::wsjt::now_ms();
        let store = SpotStore::open(Some(path.clone()), 24);
        assert!(store.add(&decoded("LU1ABC", now - 30_000), "rtl").is_some());
        assert!(store.add(&decoded("LU1ABC", now - 30_000), "rtl").is_none());
        assert!(store.add(&decoded("LU1ABC", now - 15_000), "rtl").is_some());
        assert!(
            store
                .add(&decoded("LU2XYZ", now - 90_000_000), "rtl")
                .is_some()
        );
        let mut no_loc = decoded("LU3QQQ", now);
        no_loc.locator = None;
        assert!(store.add(&no_loc, "rtl").is_none());
        drop(store);

        let store = SpotStore::open(Some(path.clone()), 24);
        let snap = store.snapshot();
        assert_eq!(snap.len(), 1, "el de hace 25 h se descarta");
        assert_eq!(snap[0].time, now - 15_000);
        assert_eq!(snap[0].band.as_deref(), Some("20 m"));
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 1);
    }
}
