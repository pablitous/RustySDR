//! API para consultar datos del receptor desde otros programas (`/api/public/v1`), con claves.
//!
//! Viene apagada. Qué se puede consultar se elige en la configuración (`[api]`). Las claves se guardan en
//! `api_keys.json`, junto a `config.toml`: solo su hash, así que cada una se muestra una única vez, al crearla.
//! Lo consultado se cuenta en memoria: al reiniciar, empieza de nuevo.

use crate::AppState;
use crate::admin::{Admin, ApiError, bad, internal, with_lang};
use crate::decode::spots::Spot;
use crate::decode::wsjt::now_ms;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use rsdr_core::text;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MINUTE: i64 = 60_000;
const DAY: i64 = 86_400_000;
const NAME_MAX_CHARS: usize = 60;
const MAX_KEYS: usize = 500;

pub fn routes() -> Router<Arc<AppState>> {
    let public = Router::new()
        .route("/api/public/v1/ships", get(ships).options(preflight))
        .layer(axum::middleware::map_response(any_origin));
    Router::new()
        .route("/api/v2/admin/api-keys", get(list).post(create))
        .route("/api/v2/admin/api-keys/{id}", put(change).delete(remove))
        .merge(public)
        .layer(axum::middleware::from_fn(with_lang))
}

// --- Claves ---

/// Una clave, como se guarda. En los límites, 0 = sin límite.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ApiKey {
    /// La parte de la clave que no es secreta, para reconocerla.
    pub id: String,
    pub hash: String,
    /// A quién se le dio.
    pub name: String,
    pub per_minute: u32,
    pub per_day: u32,
    /// Cuándo se creó (ms desde 1970).
    pub created: i64,
}

/// Lo que se puede cambiar de una clave.
#[derive(Clone, Debug, Deserialize)]
pub struct KeySettings {
    name: String,
    per_minute: u32,
    per_day: u32,
}

/// Consultas de una clave en el minuto y en el día (UTC) en curso.
#[derive(Clone, Copy, Debug, Default)]
struct Usage {
    minute: i64,
    in_minute: u32,
    day: i64,
    in_day: u32,
    last: Option<i64>,
}

#[derive(Debug, PartialEq)]
enum Denied {
    Unknown,
    /// Se pasó del límite: en cuántos segundos puede volver a consultar.
    TooMany(i64),
}

pub struct ApiKeys {
    path: PathBuf,
    keys: Mutex<Vec<ApiKey>>,
    usage: Mutex<HashMap<String, Usage>>,
}

impl ApiKeys {
    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path.with_file_name("api_keys.json")
    }

    /// Si el archivo está roto no arranca: seguir con la lista vacía la pisaría al crear otra clave.
    pub fn open(path: PathBuf) -> anyhow::Result<Self> {
        let keys = match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s)
                .map_err(|e| anyhow::anyhow!("{} no es válido: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => anyhow::bail!("no se pudo leer {}: {e}", path.display()),
        };
        Ok(Self {
            path,
            keys: Mutex::new(keys),
            usage: Mutex::default(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn export(&self) -> Vec<ApiKey> {
        self.keys.lock().unwrap().clone()
    }

    /// Reemplaza todas, al restaurar una copia de seguridad.
    pub fn replace(&self, new: Vec<ApiKey>) -> std::io::Result<()> {
        self.edit(|keys| *keys = new)
    }

    /// Cambia la lista y la guarda. Si no se pudo guardar, queda como estaba.
    fn edit<T>(&self, f: impl FnOnce(&mut Vec<ApiKey>) -> T) -> std::io::Result<T> {
        let mut keys = self.keys.lock().unwrap();
        let mut new = keys.clone();
        let out = f(&mut new);
        let json = serde_json::to_string_pretty(&new).expect("serializable");
        crate::auth::write_private(&self.path, json.as_bytes())?;
        *keys = new;
        Ok(out)
    }

    /// Crea una clave y la devuelve entera: después no se puede volver a ver.
    fn create(&self, s: KeySettings) -> std::io::Result<String> {
        let (id, secret) = (random::<4>(), random::<24>());
        let key = format!("rsdr_{id}_{secret}");
        self.edit(|keys| {
            keys.push(ApiKey {
                id,
                hash: crate::auth::token_hash(&key),
                name: s.name,
                per_minute: s.per_minute,
                per_day: s.per_day,
                created: now_ms(),
            })
        })?;
        Ok(key)
    }

    /// `false` si no existe.
    fn change(&self, id: &str, s: KeySettings) -> std::io::Result<bool> {
        self.edit(|keys| {
            let Some(k) = keys.iter_mut().find(|k| k.id == id) else {
                return false;
            };
            (k.name, k.per_minute, k.per_day) = (s.name, s.per_minute, s.per_day);
            true
        })
    }

    fn remove(&self, id: &str) -> std::io::Result<()> {
        self.edit(|keys| keys.retain(|k| k.id != id))?;
        self.usage.lock().unwrap().remove(id);
        Ok(())
    }

    /// Cuenta una consulta hecha con esa clave, o dice por qué no se puede. Las rechazadas no se cuentan.
    fn spend(&self, given: &str, now: i64) -> Result<(), Denied> {
        let hash = crate::auth::token_hash(given);
        let key = {
            let keys = self.keys.lock().unwrap();
            let found = keys
                .iter()
                .find(|k| crate::auth::ct_eq(k.hash.as_bytes(), hash.as_bytes()));
            found.cloned().ok_or(Denied::Unknown)?
        };
        let mut all = self.usage.lock().unwrap();
        let u = all.entry(key.id).or_default();
        if u.minute != now / MINUTE {
            (u.minute, u.in_minute) = (now / MINUTE, 0);
        }
        if u.day != now / DAY {
            (u.day, u.in_day) = (now / DAY, 0);
        }
        // Lo que falta para el próximo minuto o día, redondeado para arriba.
        let wait = |period: i64| (period - now % period + 999) / 1000;
        if key.per_day > 0 && u.in_day >= key.per_day {
            return Err(Denied::TooMany(wait(DAY)));
        }
        if key.per_minute > 0 && u.in_minute >= key.per_minute {
            return Err(Denied::TooMany(wait(MINUTE)));
        }
        u.in_minute += 1;
        u.in_day += 1;
        u.last = Some(now);
        Ok(())
    }

    /// Lo que ve el administrador: todo menos el hash.
    fn list(&self, now: i64) -> Value {
        let usage = self.usage.lock().unwrap().clone();
        let keys = self.keys.lock().unwrap();
        keys.iter()
            .map(|k| {
                let u = usage.get(&k.id).copied().unwrap_or_default();
                json!({
                    "id": k.id,
                    "name": k.name,
                    "per_minute": k.per_minute,
                    "per_day": k.per_day,
                    "created": k.created,
                    "today": if u.day == now / DAY { u.in_day } else { 0 },
                    "last": u.last,
                })
            })
            .collect()
    }
}

fn random<const N: usize>() -> String {
    let mut raw = [0u8; N];
    getrandom::fill(&mut raw).expect("generador aleatorio del sistema");
    hex::encode(raw)
}

fn check(mut s: KeySettings) -> Result<KeySettings, ApiError> {
    s.name = s.name.trim().chars().take(NAME_MAX_CHARS).collect();
    if s.name.is_empty() {
        return Err(bad(text!(
            "Poné un nombre, para saber a quién le diste la clave.",
            "Enter a name, so you know who you gave the key to."
        )));
    }
    Ok(s)
}

async fn list(_: Admin, State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({ "keys": app.api_keys.list(now_ms()) }))
}

async fn create(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Json(s): Json<KeySettings>,
) -> Result<Json<Value>, ApiError> {
    let s = check(s)?;
    if app.api_keys.export().len() >= MAX_KEYS {
        return Err(bad(text!(
            "Ya hay {MAX_KEYS} claves: borrá alguna.",
            "There are already {MAX_KEYS} keys: delete one."
        )));
    }
    let name = s.name.clone();
    let key = app.api_keys.create(s).map_err(internal)?;
    tracing::info!("{} creó una clave de la API para {name:?}", admin.user);
    Ok(Json(
        json!({ "key": key, "keys": app.api_keys.list(now_ms()) }),
    ))
}

async fn change(
    _: Admin,
    State(app): State<Arc<AppState>>,
    UrlPath(id): UrlPath<String>,
    Json(s): Json<KeySettings>,
) -> Result<Json<Value>, ApiError> {
    if !app.api_keys.change(&id, check(s)?).map_err(internal)? {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            text!("Esa clave ya no existe.", "That key no longer exists."),
        ));
    }
    Ok(Json(json!({ "keys": app.api_keys.list(now_ms()) })))
}

async fn remove(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    app.api_keys.remove(&id).map_err(internal)?;
    tracing::info!("{} borró la clave de la API {id}", admin.user);
    Ok(Json(json!({ "keys": app.api_keys.list(now_ms()) })))
}

// --- Consultas ---

/// Se puede consultar desde la página de otro sitio. No usa cookies: sin la clave no hay nada que ver.
async fn any_origin(mut r: Response) -> Response {
    let h = r.headers_mut();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("authorization, x-api-key"),
    );
    h.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("retry-after"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Lo que pregunta el navegador antes de mandar la clave a otro sitio.
async fn preflight() -> StatusCode {
    StatusCode::NO_CONTENT
}

fn given_key(headers: &HeaderMap) -> Option<&str> {
    let text = |name: &str| headers.get(name)?.to_str().ok();
    text("x-api-key")
        .or_else(|| {
            let (kind, key) = text("authorization")?.split_once(' ')?;
            kind.eq_ignore_ascii_case("bearer").then_some(key)
        })
        .map(str::trim)
}

/// Revisa que la API esté prendida, la clave, que esos datos se compartan y los límites.
fn admit(app: &AppState, headers: &HeaderMap, shared: bool) -> Result<(), Response> {
    let deny = |code, t| Err(ApiError(code, t).into_response());
    if !app.live().config.api.enabled {
        return deny(
            StatusCode::NOT_FOUND,
            text!(
                "La API de este receptor está apagada.",
                "The API of this receiver is turned off."
            ),
        );
    }
    let spent = match given_key(headers) {
        // Con la clave bien pero sin datos para dar, no se gasta una consulta.
        Some(key) if shared => app.api_keys.spend(key, now_ms()),
        Some(key) if app.api_keys.knows(key) => {
            return deny(
                StatusCode::FORBIDDEN,
                text!(
                    "Este receptor no comparte esos datos.",
                    "This receiver does not share that data."
                ),
            );
        }
        _ => Err(Denied::Unknown),
    };
    match spent {
        Ok(()) => Ok(()),
        Err(Denied::Unknown) => deny(
            StatusCode::UNAUTHORIZED,
            text!(
                "Falta la clave de la API, o no es válida.",
                "The API key is missing or not valid."
            ),
        ),
        Err(Denied::TooMany(seconds)) => {
            let e = ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                text!(
                    "Llegaste al límite de consultas de esta clave. Probá de nuevo en {seconds} s.",
                    "You reached the request limit of this key. Try again in {seconds} s."
                ),
            );
            Err(([(header::RETRY_AFTER, seconds.to_string())], e).into_response())
        }
    }
}

impl ApiKeys {
    fn knows(&self, given: &str) -> bool {
        let hash = crate::auth::token_hash(given);
        let keys = self.keys.lock().unwrap();
        keys.iter()
            .any(|k| crate::auth::ct_eq(k.hash.as_bytes(), hash.as_bytes()))
    }
}

#[derive(Deserialize)]
struct Recent {
    /// Solo lo recibido en los últimos minutos.
    minutes: Option<u32>,
}

async fn ships(
    State(app): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(q): Query<Recent>,
) -> Response {
    if let Err(no) = admit(&app, &headers, app.live().config.api.ships) {
        return no;
    }
    let now = now_ms();
    let since = q.minutes.map_or(0, |m| now - i64::from(m) * MINUTE);
    let ships: Vec<_> = app
        .spots
        .snapshot()
        .iter()
        .filter(|s| s.time >= since)
        .filter_map(ship)
        .collect();
    Json(json!({ "time": now, "count": ships.len(), "ships": ships })).into_response()
}

/// Un barco, o nada si es otra cosa: una boya, una estación costera…
fn ship(s: &Spot) -> Option<Value> {
    let a = s.ais.as_ref()?;
    if !matches!(a["kind"].as_str(), Some("vessel" | "class_b")) {
        return None;
    }
    let tenth = |v: f64| (v * 10.0).round() / 10.0;
    Some(json!({
        "mmsi": s.callsign,
        "name": s.name,
        "lat": s.lat,
        "lon": s.lon,
        "course": s.course,
        "speed_kn": s.speed_kmh.map(|v| tenth(v / 1.852)),
        "heading": a["heading"],
        "ship_type": a["ship_type"],
        "status": a["status"],
        "destination": a["destination"],
        "last_seen": s.time,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(name: &str, per_minute: u32, per_day: u32) -> KeySettings {
        KeySettings {
            name: name.into(),
            per_minute,
            per_day,
        }
    }

    #[test]
    fn limits_per_minute_and_day() {
        let dir = tempfile::tempdir().unwrap();
        let k = ApiKeys::open(dir.path().join("api_keys.json")).unwrap();
        let ana = k.create(settings("ana", 2, 3)).unwrap();
        let free = k.create(settings("libre", 0, 0)).unwrap();
        let t = 20_000 * DAY + 15_000;
        assert_eq!(k.spend("rsdr_otra", t), Err(Denied::Unknown));
        assert_eq!(k.spend(&ana, t), Ok(()));
        assert_eq!(k.spend(&ana, t), Ok(()));
        assert_eq!(k.spend(&ana, t), Err(Denied::TooMany(45)));
        assert_eq!(k.spend(&ana, t + MINUTE), Ok(()));
        // El del día manda, aunque en ese minuto todavía pueda.
        let left = (DAY - 15_000 - MINUTE) / 1000;
        assert_eq!(k.spend(&ana, t + MINUTE), Err(Denied::TooMany(left)));
        assert_eq!(k.list(t)[0]["today"], 3);
        assert_eq!(k.list(t + DAY)[0]["today"], 0);
        assert_eq!(k.spend(&ana, t + DAY), Ok(()));
        assert!((0..500).all(|_| k.spend(&free, t).is_ok()));
    }

    #[test]
    fn keys_are_saved_without_the_secret() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("api_keys.json");
        let k = ApiKeys::open(path.clone()).unwrap();
        let key = k.create(settings("ana", 1, 1)).unwrap();
        let id = k.export()[0].id.clone();
        assert!(key.starts_with(&format!("rsdr_{id}_")));
        assert!(!std::fs::read_to_string(&path).unwrap().contains(&key));
        assert!(k.list(0)[0].get("hash").is_none());

        let again = ApiKeys::open(path.clone()).unwrap();
        assert!(again.knows(&key));
        assert!(again.change(&id, settings("ana", 9, 9)).unwrap());
        assert!(!again.change("nada", settings("x", 9, 9)).unwrap());
        again.remove(&id).unwrap();
        assert!(!ApiKeys::open(path.clone()).unwrap().knows(&key));
        std::fs::write(&path, "roto").unwrap();
        assert!(ApiKeys::open(path).is_err());
    }

    #[test]
    fn key_in_either_header() {
        let with = |name: &'static str, v: &str| {
            let mut h = HeaderMap::new();
            h.insert(name, v.parse().unwrap());
            given_key(&h).map(String::from)
        };
        assert_eq!(with("x-api-key", "abc").as_deref(), Some("abc"));
        assert_eq!(with("authorization", "Bearer abc").as_deref(), Some("abc"));
        assert_eq!(with("authorization", "Basic abc"), None);
    }

    #[test]
    fn only_ships() {
        let spot = |kind: &str| -> Spot {
            serde_json::from_value(json!({
                "callsign": "701000001", "locator": "GF05", "lat": -34.5, "lon": -58.3, "mode": "ais",
                "freq": 162_000_000, "msg": "", "name": "ARA", "speed_kmh": 18.52, "time": 5,
                "ais": { "kind": kind, "ship_type": 70 },
            }))
            .unwrap()
        };
        let s = ship(&spot("vessel")).unwrap();
        assert_eq!(
            (&s["mmsi"], &s["speed_kn"]),
            (&json!("701000001"), &json!(10.0))
        );
        assert_eq!(s["ship_type"], 70);
        assert!(ship(&spot("class_b")).is_some());
        assert!(ship(&spot("aton")).is_none() && ship(&spot("base")).is_none());
    }
}
