//! Lista, reproducción y borrado de las grabaciones. Las ve quien inició sesión y, si así se
//! configuró, también los visitantes.

use crate::AppState;
use crate::admin::{Admin, ApiError, internal, session_token, with_lang};
use crate::background::Now;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use rsdr_core::text;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::SeekFrom;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v2/recordings", get(list).delete(remove))
        .route("/api/v2/recordings/{file}", get(play))
        .layer(axum::middleware::from_fn(with_lang))
}

pub fn signed_in(app: &AppState, headers: &HeaderMap) -> bool {
    session_token(headers).is_some_and(|t| app.sessions.user(&t).is_some())
}

/// Si puede escuchar las grabaciones.
fn allowed(app: &AppState, headers: &HeaderMap) -> bool {
    app.recordings.config().public || signed_in(app, headers)
}

/// Si tiene sentido mostrarle el botón.
pub fn offered(app: &AppState, headers: &HeaderMap) -> bool {
    allowed(app, headers) && (!app.recordings.is_empty() || !app.live().tasks.is_empty())
}

fn not_allowed() -> ApiError {
    ApiError(
        StatusCode::UNAUTHORIZED,
        text!(
            "Iniciá sesión para escuchar las grabaciones.",
            "Sign in to listen to the recordings."
        ),
    )
}

async fn list(
    State(app): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    if !allowed(&app, &headers) {
        return Err(not_allowed());
    }
    let owner = signed_in(&app, &headers);
    let list = app.recordings.list();
    let tasks = if owner { tasks(&app) } else { Vec::new() };
    Ok(Json(json!({
        "used_bytes": list.iter().map(|r| r.bytes).sum::<u64>(),
        "recordings": list,
        "max_mb": app.recordings.config().max_mb,
        "can_delete": owner,
        "tasks": tasks,
    })))
}

/// Lo que está programado y en qué anda.
fn tasks(app: &AppState) -> Vec<Value> {
    let live = app.live();
    let now = crate::decode::wsjt::now_ms();
    let mut all = Vec::new();
    for r in live.config.enabled_receivers() {
        let status = live.tasks.get(&r.id).map(|t| t.now());
        for (i, t) in r.recordings.iter().enumerate().filter(|(_, t)| t.enabled) {
            let Some((from, to)) = t.next(now) else {
                continue;
            };
            let state = match status.as_ref().and_then(|s| s.get(i)) {
                Some(Now::Recording) => "recording",
                Some(Now::Listening) => "listening",
                Some(Now::Waiting) => "waiting",
                _ => "scheduled",
            };
            all.push(json!({
                "receiver": r.name.as_deref().unwrap_or(&r.id),
                "name": t.name,
                "freq": t.freq.0,
                "mode": t.mode,
                "state": state,
                // `null` = siempre.
                "from": (!t.always()).then_some(from),
                "to": (!t.always()).then_some(to),
            }));
        }
    }
    all
}

#[derive(Deserialize)]
struct Files {
    files: Vec<String>,
}

async fn remove(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Json(f): Json<Files>,
) -> Result<Json<Value>, ApiError> {
    let store = app.recordings.clone();
    let removed = tokio::task::spawn_blocking(move || store.remove(&f.files))
        .await
        .map_err(internal)?
        .map_err(internal)?;
    tracing::info!("{} borró {removed} grabaciones", admin.user);
    Ok(Json(json!({ "removed": removed })))
}

/// `bytes=desde-hasta`, `bytes=desde-` o `bytes=-últimos`; `None` si no se entiende o no hay nada ahí.
fn parse_range(s: &str, len: u64) -> Option<(u64, u64)> {
    let (from, to) = s.strip_prefix("bytes=")?.split_once('-')?;
    let (from, to) = match (from.trim(), to.trim()) {
        ("", n) => (len.saturating_sub(n.parse().ok()?), len.checked_sub(1)?),
        (a, "") => (a.parse().ok()?, len.checked_sub(1)?),
        (a, b) => (
            a.parse().ok()?,
            b.parse::<u64>().ok()?.min(len.checked_sub(1)?),
        ),
    };
    (from <= to).then_some((from, to))
}

/// Con partes (`Range`): es lo que usa el reproductor para adelantar.
async fn play(
    State(app): State<Arc<AppState>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if !allowed(&app, &headers) {
        return Err(not_allowed());
    }
    let missing = || {
        ApiError(
            StatusCode::NOT_FOUND,
            text!("Esa grabación ya no está.", "That recording is gone."),
        )
    };
    let path = app.recordings.path(&file).ok_or_else(missing)?;
    let mut f = tokio::fs::File::open(path).await.map_err(|_| missing())?;
    let len = f.metadata().await.map_err(internal)?.len();
    let asked = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let range = match asked {
        // Varias partes a la vez no se usan: va todo.
        Some(r) if !r.contains(',') => match parse_range(r, len) {
            Some(r) => Some(r),
            None => {
                let all = format!("bytes */{len}");
                return Ok((
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [(header::CONTENT_RANGE, all)],
                )
                    .into_response());
            }
        },
        _ => None,
    };
    let (from, to) = range.unwrap_or((0, len.max(1) - 1));
    f.seek(SeekFrom::Start(from)).await.map_err(internal)?;
    let left = if len == 0 { 0 } else { to - from + 1 };
    let stream = futures_util::stream::try_unfold((f, left), |(mut f, left)| async move {
        if left == 0 {
            return Ok::<_, std::io::Error>(None);
        }
        let mut buf = vec![0; left.min(64 * 1024) as usize];
        let n = f.read(&mut buf).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf.truncate(n);
        Ok(Some((Bytes::from(buf), (f, left - n as u64))))
    });
    let kind = if file.ends_with(".wav") {
        "audio/wav"
    } else {
        "audio/ogg"
    };
    let mut r = Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(header::CONTENT_LENGTH, left)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "private, max-age=86400");
    if range.is_some() {
        r = r
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {from}-{to}/{len}"));
    }
    r.body(Body::from_stream(stream)).map_err(internal)
}

#[cfg(test)]
mod tests {
    use super::parse_range;

    #[test]
    fn ranges() {
        for (text, want) in [
            ("bytes=0-", Some((0, 99))),
            ("bytes=10-19", Some((10, 19))),
            ("bytes=90-500", Some((90, 99))),
            ("bytes=-10", Some((90, 99))),
            ("bytes=-500", Some((0, 99))),
            ("bytes=100-", None),
            ("bytes=20-10", None),
            ("renglones=1-2", None),
        ] {
            assert_eq!(parse_range(text, 100), want, "{text}");
        }
        assert_eq!(parse_range("bytes=0-", 0), None);
    }
}
