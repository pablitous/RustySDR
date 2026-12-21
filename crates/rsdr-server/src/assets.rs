//! La SPA (carpeta `web/dist`) va embebida en el binario: un solo archivo para distribuir.

use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct Assets;

pub async fn serve(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if let Some(file) = Assets::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let cache = if path.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return (
            [
                (header::CONTENT_TYPE, mime.as_ref()),
                (header::CACHE_CONTROL, cache),
            ],
            file.data,
        )
            .into_response();
    }
    // Rutas de la SPA: devolver index.html; sin SPA compilada, un aviso claro.
    match Assets::get("index.html") {
        Some(index) if !path.starts_with("api/") => {
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], index.data).into_response()
        }
        Some(_) => StatusCode::NOT_FOUND.into_response(),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            "La interfaz web no está compilada. Ejecutá `npm run build` en la carpeta web/ y recompilá RustySDR.\n\
             The web interface is not built. Run `npm run build` in the web/ folder and rebuild RustySDR.",
        )
            .into_response(),
    }
}
