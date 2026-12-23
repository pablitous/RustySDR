//! App de escritorio: arranca el mismo servidor RustySDR dentro del proceso y muestra la web en ventanas propias.
//!
//! Por defecto escucha solo en 127.0.0.1; con `server.bind = "0.0.0.0"` en la configuración
//! el escritorio también comparte el receptor en la red local.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod windows;

use rsdr_core::Config;
use std::path::PathBuf;
use tauri::{Manager, Url};

/// Puertos que se prueban si el de la configuración está ocupado, por ejemplo por otro RustySDR.
const PORTS: u16 = 10;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("info").init();

    tauri::Builder::default()
        // Abrirla de nuevo trae al frente la que ya está: dos a la vez se pelearían por el receptor.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            windows::show(app, windows::MAIN);
        }))
        .setup(|app| {
            let dir = app.path().app_config_dir()?;
            std::fs::create_dir_all(&dir)?;
            let cfg_path: PathBuf = dir.join("config.toml");
            let mut config = Config::load(cfg_path.exists().then_some(cfg_path.as_path()))?;
            if std::env::var_os("RSDR_SERVER__BIND").is_none() && !cfg_path.exists() {
                config.server.bind = "127.0.0.1".into();
            }

            // El servidor corre en su propio runtime de Tokio, en un hilo aparte.
            let rt = tokio::runtime::Runtime::new()?;
            let listener = rt.block_on(listen(&config))?;
            let addr = listener.local_addr()?;
            std::thread::spawn(move || {
                if let Err(e) = rt.block_on(rsdr_server::serve(config, cfg_path, listener)) {
                    tracing::error!("el servidor se detuvo: {e:#}");
                }
            });

            let base: Url = if addr.ip().is_unspecified() {
                format!("http://127.0.0.1:{}/", addr.port())
            } else {
                format!("http://{addr}/")
            }
            .parse()?;
            windows::open(app.handle(), &base, base.clone())?;
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}

/// Escucha en el puerto de la configuración o, si está ocupado, en alguno de los que siguen.
async fn listen(config: &Config) -> anyhow::Result<tokio::net::TcpListener> {
    let first = match rsdr_server::bind(config).await {
        Ok(l) => return Ok(l),
        Err(e) => e,
    };
    // La configuración queda como está: el cambio es solo por esta vez.
    let mut other = config.clone();
    for i in 1..=PORTS {
        other.server.port = config.server.port.saturating_add(i);
        if let Ok(l) = rsdr_server::bind(&other).await {
            tracing::warn!("{first:#}: se usa el puerto {}", other.server.port);
            return Ok(l);
        }
    }
    Err(first)
}
