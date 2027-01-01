//! API de la pantalla de configuración: inicio de sesión, configuración y usuarios.
//!
//! Todo lo que está bajo `/api/v2/admin` pide una sesión iniciada. El primer usuario se puede
//! crear desde la web solo si se entra desde la misma máquina (127.0.0.1), o con `rustysdr user add`.

use crate::AppState;
use crate::auth::{LISTEN_COOKIE, LISTEN_TTL, SESSION_COOKIE, SESSION_TTL, UserError};
use crate::clients::{Net, client_ip};
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router, body::Bytes};
use rsdr_core::{Config, Lang, Text, text};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v2/auth/me", get(me))
        .route("/api/v2/auth/login", post(login))
        .route("/api/v2/auth/logout", post(logout))
        .route("/api/v2/auth/setup", post(setup))
        .route("/api/v2/auth/listen", post(listen))
        .route("/api/v2/admin/config", get(get_config).put(put_config))
        .route("/api/v2/admin/devices", get(devices))
        .route("/api/v2/admin/devices/soapy", get(soapy_devices))
        .route("/api/v2/admin/users", get(list_users).post(add_user))
        .route("/api/v2/admin/users/{name}", delete(remove_user))
        .route("/api/v2/admin/password", post(change_password))
        .route("/api/v2/admin/backup", get(download_backup))
        .route(
            "/api/v2/admin/restore",
            // La copia puede traer una lista de aviones grande.
            post(restore_backup).layer(DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route("/api/v2/admin/clients", get(list_clients))
        .route("/api/v2/admin/clients/{id}", delete(kick_client))
        .route("/api/v2/admin/bans", post(add_ban).delete(remove_ban))
        .route("/api/v2/admin/reports", get(reports))
        .route("/api/v2/admin/chat", post(announce).delete(clear_chat))
        .layer(axum::middleware::from_fn(with_lang))
}

tokio::task_local! {
    /// Idioma de la petición en curso, para los mensajes de error.
    static LANG: Lang;
}

/// Toma el idioma de `Accept-Language` (la interfaz manda el elegido).
pub(crate) async fn with_lang(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let lang = req
        .headers()
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .map(Lang::from_accept_language)
        .unwrap_or_default();
    LANG.scope(lang, next.run(req)).await
}

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub Text);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let lang = LANG.try_with(|l| *l).unwrap_or_default();
        (self.0, Json(json!({ "error": self.1.get(lang) }))).into_response()
    }
}

/// Error interno (de otra biblioteca o del sistema): el mismo texto en todos los idiomas.
pub(crate) fn internal(e: impl std::fmt::Display) -> ApiError {
    ApiError(StatusCode::INTERNAL_SERVER_ERROR, Text::same(e.to_string()))
}

impl From<UserError> for ApiError {
    fn from(e: UserError) -> Self {
        let code = match e {
            UserError::Read { .. } | UserError::Parse { .. } | UserError::Write { .. } => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
            UserError::NotFound(_) => StatusCode::NOT_FOUND,
            _ => StatusCode::BAD_REQUEST,
        };
        ApiError(code, e.text())
    }
}

pub(crate) fn bad(msg: Text) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg)
}

pub(crate) fn session_token(headers: &HeaderMap) -> Option<String> {
    cookie(headers, SESSION_COOKIE)
}

/// Si puede escuchar: no hay contraseña, la puso, o inició sesión.
pub(crate) fn may_listen(app: &AppState, headers: &HeaderMap) -> bool {
    let live = app.live();
    let password = &live.config.access.password;
    if password.is_empty() {
        return true;
    }
    let right = crate::auth::listen_token(password);
    let given = cookie(headers, LISTEN_COOKIE).unwrap_or_default();
    crate::auth::ct_eq(given.as_bytes(), right.as_bytes())
        || session_token(headers).is_some_and(|t| app.sessions.user(&t).is_some())
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| {
            let (k, v) = kv.trim().split_once('=')?;
            (k == name).then(|| v.to_string())
        })
}

/// Usuario con sesión iniciada.
pub struct Admin {
    pub user: String,
    token: String,
}

impl FromRequestParts<Arc<AppState>> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let token = session_token(&parts.headers);
        let user = token.as_deref().and_then(|t| state.sessions.user(t));
        match (user, token) {
            (Some(user), Some(token)) => Ok(Admin { user, token }),
            _ => Err(ApiError(
                StatusCode::UNAUTHORIZED,
                text!(
                    "Iniciá sesión para cambiar la configuración.",
                    "Sign in to change the settings."
                ),
            )),
        }
    }
}

// --- Visitantes ---

fn visitors(app: &AppState) -> Json<Value> {
    Json(json!({ "clients": app.clients.list(), "bans": app.clients.bans() }))
}

async fn list_clients(_: Admin, State(app): State<Arc<AppState>>) -> Json<Value> {
    visitors(&app)
}

async fn kick_client(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Path(id): Path<u64>,
) -> Json<Value> {
    if app.clients.kick(id) {
        tracing::info!("{} cerró la conexión {id}", admin.user);
        // La conexión tarda un instante en irse de la lista.
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    visitors(&app)
}

#[derive(Deserialize)]
struct NewBan {
    net: String,
    #[serde(default)]
    note: String,
    /// Sin valor, para siempre.
    #[serde(default)]
    hours: Option<u32>,
}

async fn add_ban(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(b): Json<NewBan>,
) -> Result<Json<Value>, ApiError> {
    let Ok(net) = b.net.parse::<Net>() else {
        let net = b.net.trim();
        return Err(bad(text!(
            "{net:?} no es una dirección válida. Ejemplos: 203.0.113.7 o 203.0.113.0/24",
            "{net:?} is not a valid address. Examples: 203.0.113.7 or 203.0.113.0/24"
        )));
    };
    let mine = client_ip(peer, &headers, app.live().config.access.trust_proxy);
    if net.contains(mine) {
        return Err(bad(text!(
            "Esa es tu propia dirección ({mine}): te quedarías afuera. Si todos los visitantes aparecen con ella, hay un proxy adelante: activá «Hay un proxy inverso».",
            "That is your own address ({mine}): you would lock yourself out. If every visitor shows up with it, there is a proxy in front: turn on “There is a reverse proxy”."
        )));
    }
    app.clients.ban(net, &b.note, b.hours).map_err(internal)?;
    tracing::info!("{} bloqueó {net}", admin.user);
    tokio::time::sleep(Duration::from_millis(200)).await;
    Ok(visitors(&app))
}

#[derive(Deserialize)]
struct OldBan {
    net: String,
}

async fn remove_ban(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Json(b): Json<OldBan>,
) -> Result<Json<Value>, ApiError> {
    app.clients.unban(&b.net).map_err(internal)?;
    tracing::info!("{} desbloqueó {}", admin.user, b.net);
    Ok(visitors(&app))
}

#[derive(Deserialize)]
struct Announcement {
    text: String,
}

/// Un aviso para todos los conectados. Llega aunque el chat esté apagado.
async fn announce(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Json(a): Json<Announcement>,
) -> Json<Value> {
    Json(json!({ "sent": app.clients.announce(&admin.user, &a.text) }))
}

async fn clear_chat(_: Admin, State(app): State<Arc<AppState>>) -> Json<Value> {
    app.clients.clear_chat();
    Json(json!({ "cleared": true }))
}

/// Conexión directa desde la misma máquina (no a través de un proxy inverso).
fn is_local(peer: SocketAddr, headers: &HeaderMap) -> bool {
    let proxied = ["x-forwarded-for", "forwarded", "x-real-ip"]
        .iter()
        .any(|h| headers.contains_key(*h));
    peer.ip().is_loopback() && !proxied
}

fn session_cookie(headers: &HeaderMap, token: &str, max_age: u64) -> HeaderValue {
    set_cookie(headers, SESSION_COOKIE, token, max_age)
}

fn set_cookie(headers: &HeaderMap, name: &str, token: &str, max_age: u64) -> HeaderValue {
    let https = headers
        .get("x-forwarded-proto")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"https"));
    let secure = if https { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{name}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}"
    ))
    .expect("cookie ASCII")
}

#[derive(Deserialize)]
struct Credentials {
    user: String,
    password: String,
}

async fn me(
    State(app): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Json<Value> {
    let user = session_token(&headers).and_then(|t| app.sessions.user(&t));
    let setup_required = app.users.is_empty();
    Json(json!({
        "user": user,
        "setup_required": setup_required,
        "setup_allowed": setup_required && is_local(peer, &headers),
    }))
}

async fn login(
    State(app): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(c): Json<Credentials>,
) -> Result<Response, ApiError> {
    let app2 = app.clone();
    let user = c.user.clone();
    let ok = tokio::task::spawn_blocking(move || app2.users.verify(&user, &c.password))
        .await
        .unwrap_or(false);
    if !ok {
        // Frena los intentos de adivinar contraseñas.
        tokio::time::sleep(Duration::from_secs(1)).await;
        tracing::warn!("inicio de sesión fallido para {:?}", c.user);
        return Err(ApiError(
            StatusCode::UNAUTHORIZED,
            text!(
                "Usuario o contraseña incorrectos.",
                "Wrong user or password."
            ),
        ));
    }
    tracing::info!("{} inició sesión", c.user);
    let token = app.sessions.create(&c.user);
    Ok((
        [(
            header::SET_COOKIE,
            session_cookie(&headers, &token, SESSION_TTL.as_secs()),
        )],
        Json(json!({ "user": c.user })),
    )
        .into_response())
}

async fn logout(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if let Some(t) = session_token(&headers) {
        app.sessions.remove(&t);
    }
    (
        [(header::SET_COOKIE, session_cookie(&headers, "", 0))],
        Json(json!({ "ok": true })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct ListenPassword {
    password: String,
}

/// La contraseña para escuchar, si el receptor es privado.
async fn listen(
    State(app): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(p): Json<ListenPassword>,
) -> Result<Response, ApiError> {
    let access = app.live().config.access.clone();
    if !app
        .clients
        .may_try(client_ip(peer, &headers, access.trust_proxy))
    {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            text!(
                "Demasiados intentos. Esperá unos segundos.",
                "Too many attempts. Wait a few seconds."
            ),
        ));
    }
    let token = crate::auth::listen_token(&access.password);
    let given = crate::auth::listen_token(&p.password);
    if !crate::auth::ct_eq(token.as_bytes(), given.as_bytes()) {
        return Err(ApiError(
            StatusCode::UNAUTHORIZED,
            text!("Esa no es la contraseña.", "That is not the password."),
        ));
    }
    let cookie = set_cookie(&headers, LISTEN_COOKIE, &token, LISTEN_TTL.as_secs());
    Ok(([(header::SET_COOKIE, cookie)], Json(json!({ "ok": true }))).into_response())
}

/// Crea el primer usuario. Solo desde la misma máquina y mientras no haya ninguno.
async fn setup(
    State(app): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(c): Json<Credentials>,
) -> Result<Response, ApiError> {
    if !app.users.is_empty() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            text!(
                "Ya hay un usuario administrador; iniciá sesión.",
                "There is already an admin user; sign in."
            ),
        ));
    }
    if !is_local(peer, &headers) {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            text!(
                "El primer usuario se crea desde la misma máquina (http://127.0.0.1) o con `rustysdr user add <nombre>`.",
                "The first user is created from the same machine (http://127.0.0.1) or with `rustysdr user add <name>`."
            ),
        ));
    }
    let app2 = app.clone();
    let (user, pw) = (c.user.clone(), c.password);
    tokio::task::spawn_blocking(move || app2.users.add(&user, &pw))
        .await
        .map_err(internal)??;
    tracing::info!("usuario administrador {:?} creado", c.user);
    let token = app.sessions.create(&c.user);
    Ok((
        [(
            header::SET_COOKIE,
            session_cookie(&headers, &token, SESSION_TTL.as_secs()),
        )],
        Json(json!({ "user": c.user })),
    )
        .into_response())
}

/// Variables `RSDR_*__*` definidas: pisan al archivo, así que la interfaz las avisa.
fn env_overrides() -> Vec<String> {
    let mut v: Vec<String> = std::env::vars()
        .map(|(k, _)| k)
        .filter(|k| k.starts_with("RSDR_") && k.contains("__"))
        .collect();
    v.sort();
    v
}

async fn get_config(_: Admin, State(app): State<Arc<AppState>>) -> Json<Value> {
    let live = app.live();
    Json(json!({
        "config": live.config,
        "path": std::path::absolute(&app.config_path)
            .unwrap_or_else(|_| app.config_path.clone())
            .display()
            .to_string(),
        "env_overrides": env_overrides(),
        "modes": crate::decode::mode_list().into_iter().map(|m| m.name).collect::<Vec<_>>(),
        "default_profiles": rsdr_core::config::default_profiles_in(LANG.try_with(|l| *l).unwrap_or_default()),
        "wsjt": {
            "jt9": live.tools.jt9.as_ref().map(|p| p.display().to_string()),
            "wsprd": live.tools.wsprd.as_ref().map(|p| p.display().to_string()),
            "rtl_433": live.tools.rtl_433.as_ref().map(|p| p.display().to_string()),
        },
    }))
}

async fn put_config(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let config: Config = serde_json::from_slice(&body)
        .map_err(|e| bad(text!("datos inválidos: {e}", "invalid data: {e}")))?;
    let config = config.finish().map_err(|e| bad(e.text()))?;
    check_modes(&config)?;
    backup_file(&app.config_path, "config", "toml");
    crate::auth::write_private(&app.config_path, config.to_toml().as_bytes()).map_err(|e| {
        let path = app.config_path.display();
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            text!(
                "no se pudo guardar {path}: {e}",
                "could not save {path}: {e}"
            ),
        )
    })?;
    tracing::info!(
        "{} guardó la configuración en {}",
        admin.user,
        app.config_path.display()
    );
    let restart = app
        .apply(config)
        .await
        .map_err(|e| internal(format!("{e:#}")))?;
    Ok(Json(json!({ "saved": true, "restart_required": restart })))
}

/// Cómo les va a los reportes prendidos.
async fn reports(_: Admin, State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(json!(app.reports.status()))
}

async fn devices(_: Admin) -> Json<Value> {
    let rtlsdr = tokio::task::spawn_blocking(rsdr_device::rtlsdr_count)
        .await
        .unwrap_or(0);
    Json(json!({ "rtlsdr": rtlsdr }))
}

#[derive(Deserialize)]
struct SoapyQuery {
    /// Qué equipo describir; sin esto, la lista de los conectados.
    args: Option<String>,
}

async fn soapy_devices(_: Admin, Query(q): Query<SoapyQuery>) -> Result<Json<Value>, ApiError> {
    let bad = |t: Text| ApiError(StatusCode::BAD_GATEWAY, t);
    let out = tokio::task::spawn_blocking(move || match q.args {
        Some(args) => rsdr_device::soapy::abilities(&args).map(|a| {
            let stages: Vec<_> = a
                .stages
                .iter()
                .map(|(name, min, max)| json!({ "name": name, "min": min, "max": max }))
                .collect();
            json!({
                "hardware": a.hardware,
                "antennas": a.antennas,
                "gain": [a.gain.0, a.gain.1],
                "stages": stages,
                "agc": a.agc,
                "rates": a.rates,
            })
        }),
        None => rsdr_device::soapy::find().map(|list| {
            list.iter()
                .map(|f| json!({ "label": f.label, "args": f.args }))
                .collect()
        }),
    })
    .await
    .map_err(internal)?
    .map_err(bad)?;
    Ok(Json(out))
}

async fn list_users(_: Admin, State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(json!(app.users.list()))
}

async fn add_user(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Json(c): Json<Credentials>,
) -> Result<Json<Value>, ApiError> {
    let app2 = app.clone();
    let user = c.user.clone();
    tokio::task::spawn_blocking(move || app2.users.add(&user, &c.password))
        .await
        .map_err(internal)??;
    tracing::info!("{} creó el usuario {:?}", admin.user, c.user);
    Ok(Json(json!(app.users.list())))
}

async fn remove_user(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if name == admin.user {
        return Err(bad(text!(
            "No podés borrar tu propio usuario.",
            "You cannot delete your own user."
        )));
    }
    app.users.remove(&name)?;
    app.sessions.remove_user(&name, None);
    app.bookmarks.remove_user(&name).map_err(internal)?;
    tracing::info!("{} borró el usuario {name:?}", admin.user);
    Ok(Json(json!(app.users.list())))
}

#[derive(Deserialize)]
struct PasswordChange {
    current: String,
    new: String,
}

async fn change_password(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Json(p): Json<PasswordChange>,
) -> Result<Json<Value>, ApiError> {
    let app2 = app.clone();
    let user = admin.user.clone();
    tokio::task::spawn_blocking(move || {
        if !app2.users.verify(&user, &p.current) {
            return Err(ApiError(
                StatusCode::FORBIDDEN,
                text!(
                    "La contraseña actual no es correcta.",
                    "The current password is not correct."
                ),
            ));
        }
        app2.users
            .set_password(&user, &p.new)
            .map_err(ApiError::from)
    })
    .await
    .map_err(internal)??;
    // Las otras sesiones de este usuario se cierran.
    app.sessions.remove_user(&admin.user, Some(&admin.token));
    Ok(Json(json!({ "ok": true })))
}

fn check_modes(config: &Config) -> Result<(), ApiError> {
    let recordings = config.receivers.iter().flat_map(|r| &r.recordings);
    let recordings = recordings.map(|t| (&t.name, &t.mode));
    let downlinks = config.satellites.list.iter();
    let downlinks = downlinks.flat_map(|s| s.downlinks.iter().map(|d| (&s.name, &d.mode)));
    for (name, mode) in recordings.chain(downlinks) {
        if mode.parse::<crate::decode::ListenMode>().is_err() {
            return Err(bad(text!(
                "{name:?}: modo desconocido {mode:?}",
                "{name:?}: unknown mode {mode:?}"
            )));
        }
    }
    for r in &config.receivers {
        for p in &r.profiles {
            if p.mode.parse::<crate::decode::ListenMode>().is_err() {
                let (name, id, mode) = (&p.name, &r.id, &p.mode);
                return Err(bad(text!(
                    "perfil {name:?} de {id:?}: modo desconocido {mode:?}",
                    "profile {name:?} of {id:?}: unknown mode {mode:?}"
                )));
            }
        }
    }
    Ok(())
}

/// Fecha y hora UTC para nombres de archivo: `20261220-213005`.
fn stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Días desde 1970 a fecha civil (algoritmo de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Antes de reescribir un archivo, guarda una copia en `backups/` (quedan las últimas 10 de cada tipo).
pub(crate) fn backup_file(path: &std::path::Path, kind: &str, ext: &str) {
    if !path.exists() {
        return;
    }
    let dir = path
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join("backups");
    let dest = dir.join(format!("{kind}-{}.{ext}", stamp()));
    let res = std::fs::create_dir_all(&dir).and_then(|_| std::fs::copy(path, &dest));
    if let Err(e) = res {
        tracing::warn!("no se pudo hacer la copia {}: {e}", dest.display());
        return;
    }
    let prefix = format!("{kind}-");
    let mut old: Vec<_> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(ext))
        })
        .collect();
    old.sort();
    let excess = old.len().saturating_sub(10);
    for p in &old[..excess] {
        let _ = std::fs::remove_file(p);
    }
}

const BACKUP_FORMAT: &str = "rustysdr-backup";

/// Copia de seguridad completa en un solo archivo JSON: configuración (tal cual el TOML),
/// usuarios (con las contraseñas cifradas) y el último estado de los receptores.
async fn download_backup(admin: Admin, State(app): State<Arc<AppState>>) -> Response {
    let config =
        std::fs::read_to_string(&app.config_path).unwrap_or_else(|_| app.live().config.to_toml());
    let now = stamp();
    let body = json!({
        "format": BACKUP_FORMAT,
        "version": 1,
        "created": now,
        "app_version": rsdr_core::VERSION,
        "config": config,
        "users": app.users.export(),
        "state": app.saved.snapshot(),
        "bookmarks": app.bookmarks.export(),
        "bans": app.clients.bans(),
        "api_keys": app.api_keys.export(),
        "selcal": app.aircraft.own(),
    });
    tracing::info!("{} descargó una copia de seguridad", admin.user);
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_str(&format!(
                    "attachment; filename=\"rustysdr-backup-{now}.json\""
                ))
                .expect("ASCII"),
            ),
        ],
        serde_json::to_string_pretty(&body).expect("serializable"),
    )
        .into_response()
}

#[derive(Deserialize)]
struct Backup {
    format: String,
    config: String,
    users: Vec<crate::auth::User>,
    #[serde(default)]
    state: Option<Value>,
    /// Falta en las copias viejas: quedan los que haya.
    #[serde(default)]
    bookmarks: Option<crate::bookmarks::ByUser>,
    #[serde(default)]
    bans: Option<Vec<crate::clients::Ban>>,
    /// Las claves de la API, sin la parte secreta.
    #[serde(default)]
    api_keys: Option<Vec<crate::public_api::ApiKey>>,
    /// La lista propia de aviones por SELCAL.
    #[serde(default)]
    selcal: Option<crate::aircraft::Own>,
}

/// Restaura una copia de seguridad. Antes guarda en `backups/` lo que había.
async fn restore_backup(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let b: Backup = serde_json::from_slice(&body).map_err(|e| {
        bad(text!(
            "el archivo no es una copia de seguridad válida: {e}",
            "the file is not a valid backup: {e}"
        ))
    })?;
    if b.format != BACKUP_FORMAT {
        return Err(bad(text!(
            "el archivo no es una copia de seguridad de RustySDR",
            "the file is not a RustySDR backup"
        )));
    }
    let config = Config::from_toml_str(&b.config).map_err(|e| {
        let e = e.text();
        bad(Text {
            es: format!("la configuración de la copia no es válida: {}", e.es),
            en: format!("the backup's configuration is not valid: {}", e.en),
        })
    })?;
    check_modes(&config)?;
    if b.users.is_empty() {
        return Err(bad(text!(
            "la copia no tiene usuarios administradores",
            "the backup has no admin users"
        )));
    }

    backup_file(&app.config_path, "config", "toml");
    backup_file(app.users.path(), "users", "json");
    crate::auth::write_private(&app.config_path, b.config.as_bytes()).map_err(internal)?;
    app.users.replace_all(b.users)?;
    if let Some(marks) = b.bookmarks {
        backup_file(app.bookmarks.path(), "bookmarks", "json");
        app.bookmarks.replace(marks).map_err(internal)?;
    }
    if let Some(bans) = b.bans {
        app.clients.replace_bans(bans).map_err(internal)?;
    }
    if let Some(keys) = b.api_keys {
        backup_file(app.api_keys.path(), "api_keys", "json");
        app.api_keys.replace(keys).map_err(internal)?;
    }
    if let Some(own) = b.selcal {
        app.aircraft.set_own(own)?;
    }
    if let Some(state) = b.state {
        app.saved.replace(state).map_err(|e| {
            bad(text!(
                "estado inválido en la copia: {e}",
                "invalid state in the backup: {e}"
            ))
        })?;
        app.saved.save_if_dirty();
    }
    tracing::info!("{} restauró una copia de seguridad", admin.user);
    let restart = app
        .apply(config)
        .await
        .map_err(|e| internal(format!("{e:#}")))?;
    // Los usuarios pueden haber cambiado: todos vuelven a iniciar sesión.
    app.sessions.clear();
    Ok(Json(json!({ "restored": true, "restart_required": restart })).into_response())
}

#[cfg(test)]
mod tests {
    #[test]
    fn stamp_format() {
        let s = super::stamp();
        assert_eq!(s.len(), 15);
        assert!(s.starts_with("20"));
        assert_eq!(&s[8..9], "-");
    }
}
