//! Servidor HTTP/WebSocket de RustySDR. Lo usan el binario `rustysdr` (servidor y Docker) y la app de escritorio.

mod admin;
mod aircraft;
mod assets;
mod audio;
pub mod auth;
mod background;
mod bandplan;
mod bookmarks;
mod broadcasts;
mod clients;
pub mod decode;
mod dsp;
mod http;
mod iq;
mod legacy;
mod listener;
pub mod persist;
mod plugins;
mod public_api;
mod receiver;
mod recordings;
mod reports;
mod rewind;
mod rig;
mod satellites;
mod statistics;
mod stats;
mod ws;

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::get};
use rsdr_core::config::ServerConfig;
use rsdr_core::{Config, VERSION};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tokio::net::TcpListener;

pub use receiver::{IqBlock, ReceiverHandle, Row};

/// La configuración en uso y sus receptores. Se reemplaza entera al guardar desde la web.
pub struct Live {
    pub config: Config,
    /// Receptores habilitados, en el orden de la configuración.
    pub receivers: Vec<Arc<ReceiverHandle>>,
    /// Programas de WSJT-X encontrados.
    pub tools: Arc<decode::wsjt::Tools>,
    pub spots: Arc<decode::spots::SpotStore>,
    pub images: Arc<decode::images::ImageStore>,
    pub(crate) aircraft: Arc<aircraft::AircraftList>,
    /// Qué se está decodificando sin oyentes, por receptor.
    background: BTreeMap<String, background::Status>,
    /// En qué andan las grabaciones programadas, por receptor.
    pub(crate) tasks: BTreeMap<String, background::Tasks>,
}

impl Live {
    fn start(
        config: Config,
        saved: &Arc<persist::StateFile>,
        spots: &Arc<decode::spots::SpotStore>,
        images: &Arc<decode::images::ImageStore>,
        aircraft: &Arc<aircraft::AircraftList>,
        recordings: &Arc<recordings::Store>,
        satellites: &Arc<satellites::Satellites>,
    ) -> anyhow::Result<Self> {
        let receivers = config
            .enabled_receivers()
            .map(|r| ReceiverHandle::start(r.clone(), &config, saved.clone()))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let d = &config.decoders;
        let tools = decode::wsjt::Tools::find(
            d.wsjt_path.as_deref(),
            d.rtl_433_path.as_deref(),
            d.decoding_depth,
        );
        match (&tools.jt9, &tools.wsprd) {
            (Some(j), Some(w)) => tracing::info!("WSJT-X: {} y {}", j.display(), w.display()),
            _ => tracing::info!("WSJT-X no encontrado: FT8, FT4 y WSPR no se decodifican"),
        }
        match &tools.rtl_433 {
            Some(p) => tracing::info!("rtl_433: {}", p.display()),
            None => tracing::info!("rtl_433 no encontrado: los sensores (ISM) no se decodifican"),
        }
        spots.set_hours(d.map_hours);
        let tools = Arc::new(tools);
        let (mut background, mut tasks) = (BTreeMap::new(), BTreeMap::new());
        let enabled: Vec<_> = config.enabled_receivers().collect();
        let sky = &config.satellites;
        let mut passes = if sky.enabled && sky.receive {
            background::share_out(&sky.list, &enabled)
        } else {
            vec![Vec::new(); enabled.len()]
        };
        for (i, (cfg, rx)) in enabled.iter().zip(&receivers).enumerate() {
            let passes = background::Passes {
                list: std::mem::take(&mut passes[i]),
                force: sky.force,
            };
            let shared = background::Shared {
                rx: rx.clone(),
                tools: tools.clone(),
                images: images.clone(),
                aircraft: aircraft.clone(),
                spots: spots.clone(),
                recordings: recordings.clone(),
                satellites: satellites.clone(),
            };
            if let Some((status, work)) = background::start(cfg, &config.server, passes, shared) {
                background.insert(rx.id.clone(), status);
                if cfg.recordings.iter().any(|t| t.enabled) {
                    tasks.insert(rx.id.clone(), work);
                }
            }
        }
        Ok(Self {
            background,
            tasks,
            config,
            receivers,
            tools,
            spots: spots.clone(),
            images: images.clone(),
            aircraft: aircraft.clone(),
        })
    }

    pub fn receiver(&self, id: &str) -> Option<&Arc<ReceiverHandle>> {
        self.receivers.iter().find(|r| r.id == id)
    }
}

pub struct AppState {
    live: RwLock<Arc<Live>>,
    /// Dónde se guarda la configuración (y, en la misma carpeta, `users.json`).
    pub config_path: PathBuf,
    /// Valores con los que arrancó el servidor: cambiarlos requiere reiniciar.
    started: ServerConfig,
    pub users: auth::UserStore,
    pub sessions: auth::Sessions,
    pub saved: Arc<persist::StateFile>,
    pub spots: Arc<decode::spots::SpotStore>,
    pub images: Arc<decode::images::ImageStore>,
    pub(crate) aircraft: Arc<aircraft::AircraftList>,
    pub(crate) broadcasts: broadcasts::Broadcasts,
    pub(crate) rig: rig::Rig,
    pub(crate) reports: reports::Reports,
    pub(crate) bookmarks: bookmarks::BookmarkStore,
    pub(crate) api_keys: public_api::ApiKeys,
    pub(crate) recordings: Arc<recordings::Store>,
    pub(crate) satellites: Arc<satellites::Satellites>,
    pub(crate) clients: Arc<clients::Clients>,
    statistics: Arc<statistics::Statistics>,
    cpu: Arc<stats::CpuSampler>,
    reload: tokio::sync::Mutex<()>,
}

impl AppState {
    pub fn live(&self) -> Arc<Live> {
        self.live.read().unwrap().clone()
    }

    /// Aplica una configuración nueva: detiene los receptores, libera el hardware y arranca
    /// los nuevos. Devuelve `true` si algún cambio necesita reiniciar RustySDR.
    pub async fn apply(&self, config: Config) -> anyhow::Result<bool> {
        let _guard = self.reload.lock().await;
        let old = self.live();
        let restart = needs_restart(&self.started, &config.server);
        let olds = old.receivers.clone();
        tokio::task::spawn_blocking(move || olds.iter().for_each(|r| r.shutdown())).await?;
        self.recordings.configure(&config.recordings);
        self.satellites.configure(&config);
        self.statistics.configure(&config);
        let live = Live::start(
            config,
            &self.saved,
            &self.spots,
            &self.images,
            &self.aircraft,
            &self.recordings,
            &self.satellites,
        )?;
        self.reports.configure(&live.config, &self.spots);
        *self.live.write().unwrap() = Arc::new(live);
        tracing::info!("configuración aplicada");
        Ok(restart)
    }
}

fn needs_restart(a: &ServerConfig, b: &ServerConfig) -> bool {
    a.bind != b.bind || a.port != b.port || a.legacy_protocol != b.legacy_protocol
}

/// Abre el puerto configurado (`server.bind`:`server.port`; puerto 0 = cualquiera libre).
pub async fn bind(config: &Config) -> anyhow::Result<TcpListener> {
    let addr = format!("{}:{}", config.server.bind, config.server.port);
    TcpListener::bind(&addr)
        .await
        .map_err(|e| anyhow::anyhow!("no se pudo escuchar en {addr}: {e}"))
}

/// Arranca los receptores y atiende conexiones hasta que el proceso termina.
///
/// `config_path` es el archivo que reescribe la pantalla de configuración; junto a él
/// se guardan los usuarios (`users.json`).
pub async fn serve(
    config: Config,
    config_path: PathBuf,
    listener: TcpListener,
) -> anyhow::Result<()> {
    let state = Arc::new(state(config, config_path)?);
    tracing::info!(
        "RustySDR {VERSION} escuchando en http://{}",
        listener.local_addr()?
    );
    if state.users.is_empty() {
        tracing::warn!(
            "no hay usuarios administradores: creá uno desde http://127.0.0.1:{}/settings en esta máquina, o con `rustysdr user add <nombre>`",
            listener.local_addr()?.port()
        );
    }
    // El último estado de los receptores se escribe cada 2 s si cambió, y al cerrar.
    let saver = state.saved.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
        loop {
            tick.tick().await;
            let s = saver.clone();
            let _ = tokio::task::spawn_blocking(move || s.save_if_dirty()).await;
        }
    });
    tokio::spawn(state.satellites.clone().refresh());
    tokio::spawn(state.aircraft.clone().keep_fresh());
    tokio::spawn(statistics::run(state.clone()));
    let saved = state.saved.clone();
    let statistics = state.statistics.clone();
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    saved.save_if_dirty();
    statistics.save_if_dirty();
    Ok(())
}

/// Después de una actualización, suma los perfiles por defecto nuevos a la configuración que hay.
fn add_new_profiles(config: &mut Config, path: &std::path::Path, saved: &persist::StateFile) {
    let known = saved.known_profiles();
    let added = config.add_new_profiles(&known);
    if !added.is_empty() {
        // Al archivo va lo que ya decía más los nuevos, sin lo que venga de variables de entorno.
        let write = || -> anyhow::Result<()> {
            let mut file = Config::from_toml_str(&std::fs::read_to_string(path)?)?;
            file.add_new_profiles(&known);
            admin::backup_file(path, "config", "toml");
            Ok(auth::write_private(path, file.to_toml().as_bytes())?)
        };
        if path.exists()
            && let Err(e) = write()
        {
            // Se intenta de nuevo la próxima vez.
            tracing::warn!("no se pudieron guardar los perfiles nuevos: {e:#}");
            return;
        }
        tracing::info!("perfiles nuevos de esta versión: {}", added.join(", "));
    }
    saved.learn_profiles();
}

pub fn state(mut config: Config, config_path: PathBuf) -> anyhow::Result<AppState> {
    let users = auth::UserStore::open(auth::UserStore::path_for(&config_path))?;
    let saved = Arc::new(persist::StateFile::open(persist::StateFile::path_for(
        &config_path,
    )));
    add_new_profiles(&mut config, &config_path, &saved);
    let sessions = auth::Sessions::open(auth::Sessions::path_for(&config_path));
    let spots = Arc::new(decode::spots::SpotStore::open(
        Some(decode::spots::SpotStore::path_for(&config_path)),
        config.decoders.map_hours,
    ));
    let images = Arc::new(decode::images::ImageStore::open(
        decode::images::ImageStore::path_for(&config_path),
    ));
    let aircraft = Arc::new(aircraft::AircraftList::open(&config_path));
    let bookmarks =
        bookmarks::BookmarkStore::open(bookmarks::BookmarkStore::path_for(&config_path));
    let api_keys = public_api::ApiKeys::open(public_api::ApiKeys::path_for(&config_path))?;
    let recordings = Arc::new(recordings::Store::open(
        recordings::Store::path_for(&config_path),
        &config.recordings,
    ));
    let satellites = Arc::new(satellites::Satellites::open(
        satellites::Satellites::path_for(&config_path),
        &config,
    ));
    let clients = Arc::new(clients::Clients::open(Some(clients::Clients::path_for(
        &config_path,
    ))));
    let statistics = Arc::new(statistics::Statistics::open(
        statistics::Statistics::path_for(&config_path),
        &config,
    ));
    let reports = reports::Reports::default();
    reports.configure(&config, &spots);
    Ok(AppState {
        broadcasts: broadcasts::Broadcasts::new(broadcasts::Broadcasts::path_for(&config_path)),
        rig: rig::Rig::default(),
        reports,
        bookmarks,
        api_keys,
        clients,
        started: config.server.clone(),
        live: RwLock::new(Arc::new(Live::start(
            config,
            &saved,
            &spots,
            &images,
            &aircraft,
            &recordings,
            &satellites,
        )?)),
        recordings,
        satellites,
        statistics,
        spots,
        images,
        aircraft,
        config_path,
        users,
        sessions,
        saved,
        cpu: Arc::new(stats::CpuSampler::new()),
        reload: tokio::sync::Mutex::new(()),
    })
}

pub fn router(state: Arc<AppState>) -> Router {
    let mut app = Router::new()
        .route("/api/v2/health", get(health))
        .route("/api/v2/status", get(status))
        .route("/api/v2/stats", get(server_stats))
        .route("/api/v2/bandplan", get(bandplan))
        .route("/api/v2/plugins", get(plugins::list))
        .route("/plugins/{file}", get(plugins::file))
        .route("/api/v2/broadcasts", get(broadcasts::now))
        .route("/api/v2/images", get(images))
        .route("/api/v2/images/{file}", get(image))
        .route("/status.json", get(legacy::status_json))
        .route("/api/v2/ws", get(ws::handler))
        .route("/api/v2/map/ws", get(ws::map_handler))
        .merge(admin::routes())
        .merge(aircraft::routes())
        .merge(bookmarks::routes())
        .merge(public_api::routes())
        .merge(recordings::routes())
        .merge(satellites::routes())
        .merge(statistics::routes())
        .merge(rig::routes());
    if state.started.legacy_protocol {
        app = app.route("/ws/", get(legacy::handler));
    }
    app.fallback(assets::serve)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            keep_out,
        ))
        .with_state(state)
}

/// Lo que pide la contraseña para escuchar, si hay una: todos los datos del receptor. La página se
/// puede abrir igual, porque es la que la pregunta, y los WebSocket contestan ellos mismos.
fn is_private(path: &str) -> bool {
    const OPEN: [&str; 5] = [
        "/api/v2/health",
        "/api/v2/status",
        "/api/v2/plugins",
        "/api/v2/ws",
        "/api/v2/map/ws",
    ];
    // La API pública pide una clave, que vale también con contraseña.
    let own = ["/api/v2/auth/", "/api/v2/admin/", "/api/public/"];
    let data = path.starts_with("/api/") || path == "/status.json" || path == "/ws/";
    data && !OPEN.contains(&path) && !own.iter().any(|p| path.starts_with(p))
}

/// Las direcciones bloqueadas no llegan a nada, ni siquiera a la página. Sin la contraseña para
/// escuchar no se llega a los datos.
async fn keep_out(
    State(app): State<Arc<AppState>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let peer = req
        .extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|c| c.0);
    if let Some(peer) = peer {
        let trust = app.live().config.access.trust_proxy;
        if app
            .clients
            .banned(clients::client_ip(peer, req.headers(), trust))
        {
            let text = clients::Bye::Banned.text();
            let both = format!("{}\n{}\n", text.es, text.en);
            return (StatusCode::FORBIDDEN, both).into_response();
        }
    }
    if is_private(req.uri().path()) && !admin::may_listen(&app, req.headers()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(req).await
}

async fn health() -> &'static str {
    "ok"
}

async fn status(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Json<serde_json::Value> {
    let live = state.live();
    if !admin::may_listen(&state, &headers) {
        return Json(serde_json::json!({
            "name": live.config.server.name,
            "version": VERSION,
            "language": live.config.server.language,
        }));
    }
    let receivers: BTreeMap<_, _> = live
        .receivers
        .iter()
        .map(|r| (r.id.clone(), r.listeners()))
        .collect();
    Json(serde_json::json!({
        "name": live.config.server.name,
        "version": VERSION,
        // Idioma predeterminado de la interfaz (`null` = el del navegador).
        "language": live.config.server.language,
        "listeners": receivers,
        // Si quien pregunta puede ver las grabaciones, y hay.
        "recordings": recordings::offered(&state, &headers),
        "satellites": state.satellites.enabled(),
        "statistics": statistics::offered(&state, &headers),
        // Qué se está decodificando sin oyentes (`null` = nada en este momento).
        "background": live.background.iter()
            .map(|(id, s)| (id.clone(), s.borrow().clone()))
            .collect::<BTreeMap<_, _>>(),
    }))
}

/// CPU del equipo y oyentes conectados, para el panel de estado.
async fn server_stats(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let clients: usize = state.live().receivers.iter().map(|r| r.listeners()).sum();
    let sampler = state.cpu.clone();
    let cpu = tokio::task::spawn_blocking(move || sampler.sample())
        .await
        .ok();
    Json(serde_json::json!({
        "clients": clients,
        "cpu_percent": cpu.map(|c| c.percent),
        "cpu_temp_c": cpu.and_then(|c| c.temp_c),
    }))
}

/// Bandas y bookmarks para la región donde está el receptor.
async fn bandplan(State(state): State<Arc<AppState>>) -> Json<bandplan::Bandplan> {
    let region = state
        .live()
        .config
        .server
        .location
        .as_ref()
        .map_or(0, |l| bandplan::itu_region(l.lat, l.lon));
    Json(bandplan::load(region))
}

/// Imágenes recibidas, de la más nueva a la más vieja.
async fn images(State(state): State<Arc<AppState>>) -> Json<Vec<rsdr_core::protocol::ImageInfo>> {
    Json(state.images.list())
}

async fn image(State(state): State<Arc<AppState>>, Path(file): Path<String>) -> Response {
    let store = state.images.clone();
    match tokio::task::spawn_blocking(move || store.read(&file)).await {
        Ok(Some(png)) => (
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            png,
        )
            .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("cerrando RustySDR");
}

#[cfg(test)]
mod tests {
    use super::is_private;

    #[test]
    fn a_private_receiver_hides_its_data_but_not_the_page() {
        for p in [
            "/status.json",
            "/ws/",
            "/api/v2/stats",
            "/api/v2/images",
            "/api/v2/images/x.png",
            "/api/v2/bookmarks",
            "/api/v2/algo-nuevo",
        ] {
            assert!(is_private(p), "{p}");
        }
        for p in [
            "/",
            "/assets/index.js",
            "/settings",
            "/api/v2/ws",
            "/api/v2/auth/listen",
        ] {
            assert!(!is_private(p), "{p}");
        }
    }
}
