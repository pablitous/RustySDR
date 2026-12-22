//! Agregados de la página: los `.js` y `.css` de la carpeta `plugins`, junto a `config.toml`, se
//! cargan en el receptor. Los pone quien administra el equipo; no se pueden subir desde la web.

use crate::AppState;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;

pub fn path_for(config_path: &FilePath) -> PathBuf {
    config_path.with_file_name("plugins")
}

/// Solo archivos sueltos de la carpeta, con nombres simples.
fn valid(name: &str) -> Option<&'static str> {
    let plain = name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    if !plain || name.starts_with('.') {
        return None;
    }
    match name.rsplit_once('.')?.1 {
        "js" => Some("text/javascript; charset=utf-8"),
        "css" => Some("text/css; charset=utf-8"),
        _ => None,
    }
}

/// `GET /api/v2/plugins`: los nombres, en orden alfabético.
pub async fn list(State(app): State<Arc<AppState>>) -> Json<Vec<String>> {
    let mut names = Vec::new();
    if let Ok(mut dir) = tokio::fs::read_dir(path_for(&app.config_path)).await {
        while let Ok(Some(f)) = dir.next_entry().await {
            let name = f.file_name().to_string_lossy().to_string();
            let file = f.file_type().await.is_ok_and(|t| t.is_file());
            if file && valid(&name).is_some() {
                names.push(name);
            }
        }
    }
    names.sort();
    Json(names)
}

/// `GET /plugins/{nombre}`.
pub async fn file(State(app): State<Arc<AppState>>, Path(name): Path<String>) -> Response {
    let Some(kind) = valid(&name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match tokio::fs::read(path_for(&app.config_path).join(&name)).await {
        Ok(data) => (
            [
                (header::CONTENT_TYPE, kind),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            data,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_scripts_and_styles_of_the_folder() {
        assert!(valid("reloj.js").is_some_and(|k| k.starts_with("text/javascript")));
        assert!(valid("mi-tema_2.css").is_some());
        for no in [
            "../config.js",
            "..\\config.js",
            "a/b.js",
            "C:x.js",
            ".oculto.js",
            "users.json",
            "js",
            "",
        ] {
            assert!(valid(no).is_none(), "{no}");
        }
    }
}
