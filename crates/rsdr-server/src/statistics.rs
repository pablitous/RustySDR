//! Estadísticas: cuántas estaciones se oyeron por día, banda y hora, hasta dónde se llegó, y qué
//! escucharon los visitantes.
//!
//! Se guarda un resumen por día (UTC) en `stats.json`, junto a `config.toml`. De los visitantes
//! solo quedan totales: ni direcciones ni nombres.

use crate::AppState;
use crate::admin::{Admin, ApiError, internal, with_lang};
use crate::clients::ClientInfo;
use crate::decode::{band, locator, wsjt::now_ms};
use crate::recordings::signed_in;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use rsdr_core::config::StatisticsConfig;
use rsdr_core::protocol::Decoded;
use rsdr_core::{Config, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
/// Quien vuelve antes de este tiempo sigue en la misma visita.
const SAME_VISIT: i64 = 30 * 60_000;
/// Cada cuánto se escribe el archivo, en minutos.
const SAVE_EVERY: u32 = 5;

/// La estación más lejana de un día.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Far {
    callsign: String,
    km: u32,
    freq: u64,
    time: i64,
}

/// Lo que se oyó en un día en una banda y un modo.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Tally {
    band: Option<String>,
    mode: String,
    messages: u32,
    /// Estaciones distintas, en el día y en cada hora.
    stations: u32,
    hours: [u32; 24],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    far: Option<Far>,
}

/// Lo que hicieron los visitantes en un día.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Visits {
    visits: u32,
    /// Minutos conectados, sumando a todos.
    minutes: u32,
    hours: [u32; 24],
    /// Los más que hubo a la vez.
    peak: u32,
    profiles: BTreeMap<String, u32>,
    modes: BTreeMap<String, u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Day {
    /// Estaciones distintas, en cualquier banda.
    stations: u32,
    heard: Vec<Tally>,
    visitors: Visits,
}

/// Lo que se sabe hoy de una estación, para contarla una sola vez.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Station {
    /// Mensajes; deja de contar en 255.
    n: u8,
    /// En qué horas se oyó, un bit por hora.
    hours: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    far: Option<Far>,
}

type Stations = HashMap<String, Station>;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    /// Por día, contados desde 1970.
    days: BTreeMap<i64, Day>,
    /// Las estaciones del último día, en el orden de `Day::heard`.
    today: Vec<Stations>,
}

#[derive(Default)]
struct Inner {
    config: StatisticsConfig,
    here: Option<(f64, f64)>,
    data: Data,
    /// Las del día, en cualquier banda.
    calls: HashSet<String>,
    /// Cuándo se vio por última vez cada dirección. No se guarda.
    seen: HashMap<IpAddr, i64>,
    dirty: bool,
}

pub struct Statistics {
    path: PathBuf,
    inner: Mutex<Inner>,
}

/// Un visitante conectado en este momento.
struct Guest {
    ip: IpAddr,
    profile: Option<String>,
    mode: String,
}

/// Kilómetros sobre la superficie de la Tierra.
fn distance_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (lat1, lat2) = (a.0.to_radians(), b.0.to_radians());
    let (dlat, dlon) = (lat2 - lat1, (b.1 - a.1).to_radians());
    let h = (dlat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

impl Inner {
    /// Pasa al día de `now` si cambió, y descarta los que ya no se guardan.
    fn day(&mut self, now: i64) -> i64 {
        let day = now.div_euclid(DAY);
        // Con el reloj atrasado se sigue sumando al último día.
        let last = self.data.days.keys().next_back().copied();
        if let Some(last) = last.filter(|l| *l >= day) {
            return last;
        }
        self.data.today.clear();
        self.calls.clear();
        self.data.days.insert(day, Day::default());
        if self.config.keep_days > 0 {
            let first = day - i64::from(self.config.keep_days) + 1;
            self.data.days = self.data.days.split_off(&first);
        }
        day
    }

    fn heard(&mut self, d: &Decoded, now: i64) {
        let day = self.day(now);
        // Los ciclos que empezaron ayer y se decodificaron hoy cuentan en la primera hora.
        let hour = ((d.time.clamp(day * DAY, (day + 1) * DAY - 1) - day * DAY) / HOUR) as usize;
        let entry = self.data.days.get_mut(&day).expect("recién creado");
        let band = band::name(d.freq);
        let same = |t: &Tally| t.mode == d.mode && t.band.as_deref() == band;
        let i = entry.heard.iter().position(same).unwrap_or_else(|| {
            entry.heard.push(Tally {
                band: band.map(String::from),
                mode: d.mode.clone(),
                ..Default::default()
            });
            entry.heard.len() - 1
        });
        self.data.today.resize_with(entry.heard.len(), HashMap::new);
        let tally = &mut entry.heard[i];
        tally.messages = tally.messages.saturating_add(1);
        self.dirty = true;
        let Some(call) = d.callsign.as_ref().filter(|c| !c.is_empty()) else {
            return;
        };
        if self.calls.insert(call.clone()) {
            entry.stations += 1;
        }
        let s = self.data.today[i].entry(call.clone()).or_insert_with(|| {
            tally.stations += 1;
            Station::default()
        });
        s.n = s.n.saturating_add(1);
        if s.hours & (1 << hour) == 0 {
            s.hours |= 1 << hour;
            tally.hours[hour] += 1;
        }
        let place = match (d.lat, d.lon) {
            (Some(lat), Some(lon)) => Some((lat, lon)),
            _ => d.locator.as_deref().and_then(locator::to_lat_lon),
        };
        if let (Some(here), Some(place)) = (self.here, place) {
            let km = distance_km(here, place).round() as u32;
            if s.far.as_ref().is_none_or(|f| f.km < km) {
                s.far = Some(Far {
                    callsign: call.clone(),
                    km,
                    freq: d.freq,
                    time: d.time,
                });
            }
        }
        // Una estación que se oyó una sola vez puede ser un error del decodificador.
        if let Some(far) = s.far.as_ref().filter(|_| s.n > 1)
            && tally.far.as_ref().is_none_or(|f| f.km < far.km)
        {
            tally.far = Some(far.clone());
        }
    }

    /// Se llama una vez por minuto con los que están.
    fn minute(&mut self, guests: &[Guest], now: i64) {
        self.seen.retain(|_, t| now - *t < SAME_VISIT);
        if guests.is_empty() {
            return;
        }
        let day = self.day(now);
        let hour = (now.rem_euclid(DAY) / HOUR) as usize;
        let v = &mut self
            .data
            .days
            .get_mut(&day)
            .expect("recién creado")
            .visitors;
        for g in guests {
            if self.seen.insert(g.ip, now).is_none() {
                v.visits += 1;
            }
            v.minutes += 1;
            v.hours[hour] += 1;
            if let Some(p) = &g.profile {
                *v.profiles.entry(p.clone()).or_default() += 1;
            }
            if !g.mode.is_empty() {
                *v.modes.entry(g.mode.clone()).or_default() += 1;
            }
        }
        v.peak = v.peak.max(guests.len() as u32);
        self.dirty = true;
    }
}

impl Statistics {
    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path.with_file_name("stats.json")
    }

    pub fn open(path: PathBuf, config: &Config) -> Self {
        let data = match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice::<Data>(&b).unwrap_or_else(|e| {
                // Se aparta en vez de pisarlo: puede tener años de datos.
                let aside = path.with_extension("json.bad");
                tracing::error!(
                    "no se pudo leer {}: {e}; queda en {}",
                    path.display(),
                    aside.display()
                );
                let _ = std::fs::rename(&path, aside);
                Data::default()
            }),
            Err(_) => Data::default(),
        };
        let calls = data.today.iter().flat_map(|s| s.keys().cloned()).collect();
        let s = Self {
            path,
            inner: Mutex::new(Inner {
                data,
                calls,
                ..Default::default()
            }),
        };
        s.configure(config);
        s
    }

    pub fn configure(&self, config: &Config) {
        let mut i = self.inner.lock().unwrap();
        i.config = config.statistics.clone();
        i.here = config.server.location.as_ref().map(|l| (l.lat, l.lon));
    }

    fn enabled(&self) -> bool {
        self.inner.lock().unwrap().config.enabled
    }

    pub fn save_if_dirty(&self) {
        let json = {
            let mut i = self.inner.lock().unwrap();
            if !std::mem::take(&mut i.dirty) {
                return;
            }
            serde_json::to_vec(&i.data).expect("serializable")
        };
        if let Err(e) = crate::auth::write_private(&self.path, &json) {
            tracing::warn!("no se pudo guardar {}: {e}", self.path.display());
            self.inner.lock().unwrap().dirty = true;
        }
    }

    fn clear(&self) {
        let mut i = self.inner.lock().unwrap();
        i.data = Data::default();
        i.calls.clear();
        i.dirty = true;
    }

    /// Los últimos `days` días que tengan algo. Las visitas van solo si se piden.
    fn view(&self, days: u32, visits: bool, now: i64) -> Value {
        let i = self.inner.lock().unwrap();
        let today = now.div_euclid(DAY);
        let from = today - i64::from(days.clamp(1, 36_500)) + 1;
        let list: Vec<Value> = i
            .data
            .days
            .range(from..)
            .map(|(n, d)| {
                let mut v = json!({ "day": n, "stations": d.stations, "heard": d.heard });
                if visits {
                    v["visitors"] = json!(d.visitors);
                }
                v
            })
            .collect();
        json!({
            "today": today,
            "first": i.data.days.keys().next(),
            "located": i.here.is_some(),
            "visitors": visits,
            "days": list,
        })
    }
}

/// Junta lo que se decodifica y cuenta a los visitantes, mientras el servidor esté andando.
pub async fn run(app: Arc<AppState>) {
    let mut heard = app.spots.heard();
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut minutes = 0;
    loop {
        tokio::select! {
            h = heard.recv() => match h {
                Ok(h) => {
                    let mut i = app.statistics.inner.lock().unwrap();
                    if i.config.enabled {
                        i.heard(&h.decoded, now_ms());
                    }
                }
                Err(RecvError::Lagged(n)) => tracing::warn!("estadísticas: {n} mensajes sin contar"),
                Err(RecvError::Closed) => return,
            },
            _ = tick.tick() => {
                if app.statistics.enabled() {
                    let guests = guests(&app);
                    app.statistics.inner.lock().unwrap().minute(&guests, now_ms());
                }
                minutes += 1;
                if minutes % SAVE_EVERY == 0 {
                    let s = app.statistics.clone();
                    let _ = tokio::task::spawn_blocking(move || s.save_if_dirty()).await;
                }
            }
        }
    }
}

/// Los visitantes conectados: ni quien inició sesión ni quien está en la misma computadora.
fn guests(app: &AppState) -> Vec<Guest> {
    let live = app.live();
    let profile = |c: &ClientInfo| {
        let i = live.receiver(&c.receiver_id)?.state().borrow().profile;
        let r = live
            .config
            .receivers
            .iter()
            .find(|r| r.id == c.receiver_id)?;
        Some(r.profiles.get(i)?.name.clone())
    };
    let clients = app.clients.list().into_iter();
    clients
        .filter(|c| c.user.is_none() && !c.ip.is_loopback())
        .map(|c| Guest {
            ip: c.ip,
            profile: profile(&c),
            mode: c.mode,
        })
        .collect()
}

/// Si tiene sentido mostrarle el botón.
pub fn offered(app: &AppState, headers: &HeaderMap) -> bool {
    let c = app.statistics.inner.lock().unwrap().config.clone();
    c.enabled && (c.public || signed_in(app, headers))
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v2/statistics", get(view).delete(clear))
        .layer(axum::middleware::from_fn(with_lang))
}

#[derive(Deserialize)]
struct Range {
    #[serde(default = "month")]
    days: u32,
}

fn month() -> u32 {
    30
}

async fn view(
    State(app): State<Arc<AppState>>,
    Query(range): Query<Range>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let owner = signed_in(&app, &headers);
    let c = app.statistics.inner.lock().unwrap().config.clone();
    if !owner && !(c.enabled && c.public) {
        return Err(ApiError(
            StatusCode::UNAUTHORIZED,
            text!(
                "Iniciá sesión para ver las estadísticas.",
                "Sign in to see the statistics."
            ),
        ));
    }
    let mut v = app.statistics.view(range.days, owner, now_ms());
    v["enabled"] = json!(c.enabled);
    Ok(Json(v))
}

async fn clear(admin: Admin, State(app): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    app.statistics.clear();
    let s = app.statistics.clone();
    tokio::task::spawn_blocking(move || s.save_if_dirty())
        .await
        .map_err(internal)?;
    tracing::info!("{} borró las estadísticas", admin.user);
    Ok(Json(json!({ "cleared": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 20_000 * DAY;

    fn config(keep_days: u32) -> Config {
        let mut c = Config::default();
        c.statistics.enabled = true;
        c.statistics.keep_days = keep_days;
        c.server.location = Some(rsdr_core::config::Location {
            lat: -34.6,
            lon: -58.4,
            ..Default::default()
        });
        c
    }

    fn msg(call: &str, loc: &str, freq: u64, time: i64) -> Decoded {
        Decoded {
            mode: "ft8".into(),
            callsign: (!call.is_empty()).then(|| call.into()),
            locator: (!loc.is_empty()).then(|| loc.into()),
            freq,
            time,
            ..Default::default()
        }
    }

    fn open(dir: &Path, keep: u32) -> Statistics {
        Statistics::open(dir.join("stats.json"), &config(keep))
    }

    #[test]
    fn distances() {
        // Buenos Aires – Madrid.
        let km = distance_km((-34.6, -58.4), (40.4, -3.7));
        assert!((km - 10_040.0).abs() < 40.0, "{km}");
        assert_eq!(distance_km((10.0, 20.0), (10.0, 20.0)), 0.0);
        let half = distance_km((0.0, 0.0), (0.0, 180.0));
        assert!((half - 20_015.0).abs() < 1.0, "{half}");
    }

    #[test]
    fn counts_each_station_once_and_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path(), 0);
        let hear = |s: &Statistics, d: Decoded| s.inner.lock().unwrap().heard(&d, d.time.max(T0));
        hear(&s, msg("EA1ABC", "IN80", 7_074_000, T0 + HOUR));
        hear(&s, msg("EA1ABC", "", 7_074_000, T0 + HOUR + 15_000));
        hear(&s, msg("EA1ABC", "", 14_074_000, T0 + 3 * HOUR));
        // Oída una sola vez: suma como estación, pero no da un récord de distancia.
        hear(&s, msg("JA1XYZ", "PM95", 7_074_000, T0 + 2 * HOUR));
        // Sin indicativo cuenta el mensaje; de un ciclo de ayer, en la primera hora.
        hear(&s, msg("", "", 7_074_000, T0 - 5_000));
        s.save_if_dirty();

        let s = open(dir.path(), 0);
        hear(&s, msg("EA1ABC", "", 7_074_000, T0 + 5 * HOUR));
        let i = s.inner.lock().unwrap();
        assert_eq!(i.data.days.len(), 1);
        let d = &i.data.days[&20_000];
        assert_eq!((d.stations, d.heard.len()), (2, 2));
        let m40 = &d.heard[0];
        assert_eq!((m40.band.as_deref(), m40.messages), (Some("40 m"), 5));
        assert_eq!(m40.stations, 2);
        assert_eq!(m40.hours[..6], [0, 1, 1, 0, 0, 1]);
        let far = m40.far.as_ref().unwrap();
        assert_eq!((far.callsign.as_str(), far.time), ("EA1ABC", T0 + HOUR));
        assert!((9_900..10_200).contains(&far.km), "{far:?}");
        assert!(d.heard[1].far.is_none());
    }

    #[test]
    fn a_new_day_starts_over_and_old_ones_go_away() {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path(), 3);
        let mut i = s.inner.lock().unwrap();
        for n in 0..5 {
            let t = T0 + n * DAY;
            i.heard(&msg("LU1AAA", "", 7_074_000, t), t);
        }
        let days: Vec<_> = i.data.days.iter().map(|(n, d)| (*n, d.stations)).collect();
        assert_eq!(days, [(20_002, 1), (20_003, 1), (20_004, 1)]);
        // El reloj se atrasó: no se pierde el día en curso.
        i.heard(&msg("LU2AAA", "", 7_074_000, T0), T0);
        assert_eq!(i.data.days[&20_004].stations, 2);
    }

    #[test]
    fn counts_visits_without_keeping_who() {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path(), 0);
        let guest = |n: u8| Guest {
            ip: IpAddr::from([192, 0, 2, n]),
            profile: Some("FM".into()),
            mode: "wfm".into(),
        };
        {
            let mut i = s.inner.lock().unwrap();
            i.minute(&[guest(1), guest(2)], T0);
            i.minute(&[guest(1)], T0 + 60_000);
            // El 2 vuelve a los diez minutos: es la misma visita. El 1, a la hora: es otra.
            i.minute(&[guest(2)], T0 + 600_000);
            i.minute(&[guest(1)], T0 + HOUR);
            let v = &i.data.days[&20_000].visitors;
            assert_eq!((v.visits, v.minutes, v.peak), (3, 5, 2));
            assert_eq!(v.hours[..2], [4, 1]);
            assert_eq!((v.profiles["FM"], v.modes["wfm"]), (5, 5));
        }
        s.save_if_dirty();
        let file = std::fs::read_to_string(dir.path().join("stats.json")).unwrap();
        assert!(!file.contains("192.0.2"), "{file}");
        assert!(s.view(30, false, T0)["days"][0].get("visitors").is_none());
        assert_eq!(s.view(30, true, T0)["days"][0]["visitors"]["visits"], 3);
    }

    #[tokio::test]
    async fn adds_what_the_decoders_hear() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = config(0);
        c.receivers.clear();
        let app = Arc::new(crate::state(c, dir.path().join("config.toml")).unwrap());
        let task = tokio::spawn(run(app.clone()));
        while app.spots.listening() == 0 {
            tokio::task::yield_now().await;
        }
        app.spots
            .add(&msg("EA1ABC", "IN80", 7_074_000, now_ms()), "rtl");
        let heard = || app.statistics.view(1, false, now_ms())["days"][0]["stations"] == 1;
        for _ in 0..200 {
            if heard() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(heard());
        task.abort();
    }

    #[test]
    fn a_damaged_file_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("stats.json"), "{cortado").unwrap();
        open(dir.path(), 0);
        let aside = std::fs::read_to_string(dir.path().join("stats.json.bad"));
        assert_eq!(aside.unwrap(), "{cortado");
    }
}
