//! App de escritorio: arranca el mismo servidor RustySDR dentro del proceso y abre una ventana con la web.
//!
//! Por defecto escucha solo en 127.0.0.1; con `server.bind = "0.0.0.0"` en la configuración
//! el escritorio también comparte el receptor en la red local.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rsdr_core::Config;
use std::path::PathBuf;
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("info").init();

    tauri::Builder::default()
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
            let listener = rt.block_on(rsdr_server::bind(&config))?;
            let addr = listener.local_addr()?;
            std::thread::spawn(move || {
                if let Err(e) = rt.block_on(rsdr_server::serve(config, cfg_path, listener)) {
                    tracing::error!("el servidor se detuvo: {e:#}");
                }
            });

            let host = if addr.ip().is_unspecified() {
                "127.0.0.1".to_string()
            } else {
                addr.ip().to_string()
            };
            let url = format!("http://{host}:{}/", addr.port());
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.parse()?))
                .title("RustySDR")
                .inner_size(1280.0, 800.0)
                .min_inner_size(800.0, 500.0)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}
