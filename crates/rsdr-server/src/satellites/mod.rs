//! Pases de satélites sobre el receptor. Las órbitas se bajan de [Celestrak](https://celestrak.org) dos
//! veces por día, sin mandar ningún dato del receptor, y quedan en `orbits.json`, junto a `config.toml`.
//! Los pases se calculan acá.

pub mod orbit;

use crate::AppState;
use crate::decode::wsjt::now_ms;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use orbit::{Observer, Orbit};
use rsdr_core::config::{Location, Satellite, SatellitesConfig};
use rsdr_core::{Config, Hz, Text, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SERVER: &str = "celestrak.org:80";
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
/// Cada cuánto se bajan. Celestrak pide no consultar más de lo que cambian (dos horas).
const REFRESH: i64 = 12 * HOUR;
const RETRY: i64 = HOUR;
/// Con elementos más viejos que esto, los horarios empiezan a correrse.
const OLD: i64 = 14 * DAY;
/// Hasta cuándo se calculan los pases, y cada cuánto se rehace la lista.
const AHEAD: i64 = 3 * DAY;
const RECALCULATE: i64 = 10 * 60_000;
/// Puntos del recorrido de cada pase por el cielo.
const PATH: i64 = 16;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Elements {
    line1: String,
    line2: String,
    /// Cuándo se bajaron.
    fetched: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Pass {
    pub norad: u32,
    pub name: String,
    pub start: i64,
    pub peak: i64,
    pub end: i64,
    pub max_elevation: f64,
    /// Azimut y elevación, de a trechos iguales.
    path: Vec<[f64; 2]>,
}

/// Un satélite de la lista, listo para calcular.
#[derive(Clone)]
struct Known {
    satellite: Satellite,
    orbit: Arc<Orbit>,
}

#[derive(Default)]
struct Inner {
    config: SatellitesConfig,
    location: Option<Location>,
    elements: BTreeMap<u32, Elements>,
    passes: Vec<Pass>,
    calculated: i64,
    /// Última vez que se intentó bajar, y qué pasó.
    tried: i64,
    problem: Option<Text>,
    /// Los que se están recibiendo.
    receiving: BTreeSet<u32>,
}

pub struct Satellites {
    path: PathBuf,
    inner: Mutex<Inner>,
}

/// La frecuencia de un satélite, corrida por su velocidad.
#[derive(Clone)]
pub struct Track {
    orbit: Arc<Orbit>,
    observer: Observer,
    freq: f64,
}

impl Track {
    /// Cuánto se corre en este momento (Hz).
    pub fn shift(&self) -> f64 {
        self.orbit
            .look(&self.observer, now_ms())
            .map_or(0.0, |l| l.doppler(self.freq))
    }
}

impl Inner {
    fn observer(&self) -> Option<Observer> {
        let l = self.location.as_ref()?;
        Some(Observer::new(l.lat, l.lon, l.altitude_m.unwrap_or(0.0)))
    }

    fn known(&self) -> Vec<Known> {
        let parse = |s: &Satellite| {
            let e = self.elements.get(&s.norad)?;
            Some(Known {
                satellite: s.clone(),
                orbit: Arc::new(Orbit::parse(&e.line1, &e.line2)?),
            })
        };
        self.config.list.iter().filter_map(parse).collect()
    }

    /// Los pases, en orden. La lista se rehace cada tanto.
    fn passes(&mut self, now: i64) -> &[Pass] {
        let on = self.config.enabled;
        if let Some(o) = self.observer().filter(|_| on)
            && (now - self.calculated).abs() >= RECALCULATE
        {
            self.calculated = now;
            let lowest = f64::from(self.config.min_elevation);
            let mut all = Vec::new();
            for k in self.known() {
                let spans = k.orbit.passes(&o, now, now + AHEAD);
                for s in spans.into_iter().filter(|s| s.max_elevation >= lowest) {
                    let look = |i: i64| {
                        let l = k.orbit.look(&o, s.start + (s.end - s.start) * i / PATH)?;
                        let round = |x: f64| (x * 10.0).round() / 10.0;
                        Some([round(l.azimuth), round(l.elevation.max(0.0))])
                    };
                    all.push(Pass {
                        norad: k.satellite.norad,
                        name: k.satellite.name.clone(),
                        start: s.start,
                        peak: s.peak,
                        end: s.end,
                        max_elevation: s.max_elevation,
                        path: (0..=PATH).filter_map(look).collect(),
                    });
                }
            }
            all.sort_by_key(|p| p.start);
            self.passes = all;
        }
        self.passes.retain(|p| p.end > now);
        &self.passes
    }
}

impl Satellites {
    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path.with_file_name("orbits.json")
    }

    pub fn open(path: PathBuf, config: &Config) -> Self {
        let elements = std::fs::read(&path)
            .ok()
            .and_then(|b| {
                serde_json::from_slice(&b)
                    .map_err(|e| tracing::warn!("ignoro {}: {e}", path.display()))
                    .ok()
            })
            .unwrap_or_default();
        let s = Self {
            path,
            inner: Mutex::new(Inner {
                elements,
                ..Default::default()
            }),
        };
        s.configure(config);
        s
    }

    pub fn configure(&self, config: &Config) {
        let mut i = self.inner.lock().unwrap();
        i.config = config.satellites.clone();
        i.location = config.server.location.clone();
        i.passes.clear();
        (i.calculated, i.tried) = (0, 0);
        i.receiving.clear();
    }

    /// Si hay algo para mostrar.
    pub fn enabled(&self) -> bool {
        self.inner.lock().unwrap().config.enabled
    }

    /// Los que están pasando ahora, con la elevación que alcanzan.
    pub fn overhead(&self, now: i64) -> Vec<(u32, f64)> {
        let mut i = self.inner.lock().unwrap();
        let here = i.passes(now).iter().filter(|p| p.start <= now);
        here.map(|p| (p.norad, p.max_elevation)).collect()
    }

    /// Cuándo empieza o termina el próximo pase.
    pub fn next_change(&self, now: i64) -> Option<i64> {
        let mut i = self.inner.lock().unwrap();
        let times = i.passes(now).iter().flat_map(|p| [p.start, p.end]);
        times.filter(|t| *t > now).min()
    }

    pub fn track(&self, norad: u32, freq: Hz) -> Option<Track> {
        let i = self.inner.lock().unwrap();
        let known = i.known().into_iter().find(|k| k.satellite.norad == norad)?;
        Some(Track {
            orbit: known.orbit,
            observer: i.observer()?,
            freq: freq.0 as f64,
        })
    }

    pub fn set_receiving(&self, norad: u32, on: bool) {
        let mut i = self.inner.lock().unwrap();
        if on {
            i.receiving.insert(norad);
        } else {
            i.receiving.remove(&norad);
        }
    }

    /// Los que hay que bajar.
    fn stale(&self, now: i64) -> Vec<u32> {
        let i = self.inner.lock().unwrap();
        if !i.config.enabled || i.location.is_none() || now - i.tried < RETRY {
            return Vec::new();
        }
        let fresh = |n: &u32| i.elements.get(n).is_some_and(|e| now - e.fetched < REFRESH);
        let all: BTreeSet<u32> = i.config.list.iter().map(|s| s.norad).collect();
        all.into_iter().filter(|n| !fresh(n)).collect()
    }

    /// Mantiene las órbitas al día.
    pub async fn refresh(self: Arc<Self>) {
        loop {
            let now = now_ms();
            let stale = self.stale(now);
            if !stale.is_empty() {
                self.inner.lock().unwrap().tried = now;
                let mut problem = None;
                for norad in stale {
                    match fetch(norad).await {
                        Ok(e) => {
                            let mut i = self.inner.lock().unwrap();
                            i.elements.insert(norad, e);
                            i.calculated = 0;
                        }
                        Err(e) => {
                            tracing::warn!("órbita del satélite {norad}: {e}");
                            problem = Some(e);
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                self.inner.lock().unwrap().problem = problem;
                self.save();
            }
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    }

    fn save(&self) {
        let data = serde_json::to_vec(&self.inner.lock().unwrap().elements);
        let written = data
            .map_err(std::io::Error::from)
            .and_then(|d| std::fs::write(&self.path, d));
        if let Err(e) = written {
            tracing::warn!("no se pudo guardar {}: {e}", self.path.display());
        }
    }

    fn view(&self, now: i64) -> Value {
        let mut i = self.inner.lock().unwrap();
        let passes = i.passes(now).to_vec();
        let observer = i.observer();
        let known = i.known();
        let satellites: Vec<Value> = i
            .config
            .list
            .iter()
            .map(|s| {
                let k = known.iter().find(|k| k.satellite.norad == s.norad);
                let look = k.zip(observer).and_then(|(k, o)| k.orbit.look(&o, now));
                let track = |k: &Known| -> Vec<[f64; 2]> {
                    // Una vuelta entera, desde ahora.
                    let at = |m: i64| k.orbit.place(now + m * 60_000);
                    let two = |x: f64| (x * 100.0).round() / 100.0;
                    let all = (0..=100).filter_map(at);
                    all.map(|p| [two(p.lat), two(p.lon)]).collect()
                };
                json!({
                    "norad": s.norad,
                    "name": s.name,
                    "receive": s.receive,
                    "downlinks": s.downlinks,
                    "receiving": i.receiving.contains(&s.norad),
                    "place": k.and_then(|k| k.orbit.place(now)),
                    "azimuth": look.map(|l| l.azimuth),
                    "elevation": look.map(|l| l.elevation),
                    "range_km": look.map(|l| l.range_km),
                    "track": k.map(track),
                    "old": k.is_some_and(|k| now - k.orbit.epoch_ms() > OLD),
                })
            })
            .collect();
        json!({
            "now": now,
            "located": observer.is_some(),
            "receive": i.config.receive,
            "min_elevation": i.config.min_elevation,
            "satellites": satellites,
            "passes": passes,
            "problem": i.problem,
        })
    }
}

async fn fetch(norad: u32) -> Result<Elements, Text> {
    let path = format!("/NORAD/elements/gp.php?CATNR={norad}&FORMAT=TLE");
    let down = |e: String| {
        text!(
            "no se pudieron bajar las órbitas de celestrak.org: {e}",
            "the orbits could not be downloaded from celestrak.org: {e}"
        )
    };
    let asked = tokio::time::timeout(
        Duration::from_secs(40),
        crate::http::get(SERVER, &path, 64 * 1024),
    );
    let (code, body) = asked
        .await
        .map_err(|_| down("timeout".into()))?
        .map_err(|e| down(e.to_string()))?;
    if code != 200 {
        return Err(down(format!("HTTP {code}")));
    }
    parse(&String::from_utf8_lossy(&body), norad).ok_or_else(|| {
        text!(
            "celestrak.org no tiene un satélite con el número {norad}",
            "celestrak.org has no satellite with the number {norad}"
        )
    })
}

/// Los elementos de ese satélite, si están bien.
fn parse(text: &str, norad: u32) -> Option<Elements> {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let i = lines.iter().position(|l| {
        l.starts_with("1 ") && l.get(2..7).and_then(|n| n.trim().parse().ok()) == Some(norad)
    })?;
    let (line1, line2) = (lines[i], *lines.get(i + 1)?);
    Orbit::parse(line1, line2)?;
    Some(Elements {
        line1: line1.into(),
        line2: line2.into(),
        fetched: now_ms(),
    })
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new().route("/api/v2/satellites", get(view))
}

async fn view(State(app): State<Arc<AppState>>) -> Json<Value> {
    let s = app.satellites.clone();
    let v = tokio::task::spawn_blocking(move || s.view(now_ms())).await;
    Json(v.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::orbit::tests::{ISS, METEOR, T0};
    use super::*;

    fn service(dir: &Path, min_elevation: u8) -> Satellites {
        let mut config = Config::from_toml_str("").unwrap();
        config.satellites.enabled = true;
        config.satellites.min_elevation = min_elevation;
        config.server.location = Some(Location {
            lat: -34.6,
            lon: -58.4,
            ..Default::default()
        });
        let elements = |l: [&str; 2]| json!({"line1": l[0], "line2": l[1], "fetched": T0});
        let path = dir.join("orbits.json");
        let all = json!({"25544": elements(ISS), "57166": elements(METEOR)});
        std::fs::write(&path, all.to_string()).unwrap();
        Satellites::open(path, &config)
    }

    #[test]
    fn only_the_high_passes_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let s = service(dir.path(), 25);
        let v = s.view(T0);
        let passes = v["passes"].as_array().unwrap();
        // Los de más de 25 grados de las primeras 24 horas (ver las referencias en `orbit`).
        let first: Vec<_> = passes
            .iter()
            .take_while(|p| p["start"].as_i64().unwrap() < T0 + DAY)
            .map(|p| {
                (
                    p["norad"].as_i64().unwrap(),
                    p["max_elevation"].as_f64().unwrap().round(),
                )
            })
            .collect();
        assert_eq!(
            first,
            [
                (57166, 33.0),
                (25544, 82.0),
                (57166, 27.0),
                (57166, 37.0),
                (25544, 42.0)
            ]
        );
        assert_eq!(passes[0]["path"].as_array().unwrap().len(), 17);
        // El que falta bajar también está en la lista, sin posición.
        let unknown = &v["satellites"][1];
        assert!(
            unknown["place"].is_null() && unknown["track"].is_null(),
            "{unknown}"
        );
    }

    #[test]
    fn knows_who_is_overhead() {
        let dir = tempfile::tempdir().unwrap();
        let s = service(dir.path(), 25);
        assert!(s.overhead(T0).is_empty());
        let start = s.next_change(T0).unwrap();
        assert!((start - T0 - 1_842_000).abs() < 3000);
        assert_eq!(s.overhead(start + 1000)[0].0, 57166);
        assert!((s.next_change(start + 1000).unwrap() - T0 - 2_721_000).abs() < 3000);
        assert!(s.track(57166, Hz(137_900_000)).is_some());
        assert!(s.track(59051, Hz(137_900_000)).is_none(), "sin órbita");
    }

    #[test]
    fn asks_only_for_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let s = service(dir.path(), 25);
        assert_eq!(s.stale(T0 + HOUR), [59051]);
        assert_eq!(s.stale(T0 + 13 * HOUR), [25544, 57166, 59051]);
        s.inner.lock().unwrap().tried = T0 + 13 * HOUR;
        assert!(s.stale(T0 + 13 * HOUR + 60_000).is_empty());
    }

    #[test]
    fn reads_what_celestrak_sends() {
        let text = format!("ISS (ZARYA)             \r\n{}\r\n{}\r\n", ISS[0], ISS[1]);
        assert_eq!(parse(&text, 25544).unwrap().line2, ISS[1]);
        assert!(parse(&text, 57166).is_none());
        assert!(parse("No GP data found", 25544).is_none());
        assert!(parse(ISS[0], 25544).is_none());
    }
}
