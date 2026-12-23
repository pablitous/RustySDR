//! Las ventanas de la aplicación. En el navegador, la configuración, el mapa y las demás páginas se abren en otra pestaña:
//! acá cada una tiene su ventana. Los enlaces a otros sitios van al navegador del sistema.

use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent};

/// La del receptor. Al cerrarla termina todo.
pub const MAIN: &str = "main";
/// Dirección a la que va una página para que se cierre su ventana: ver `web/src/ask.ts`.
const CLOSE: &str = "/close-window";
/// Cerrar dos veces seguidas cierra aunque la página no conteste.
const INSIST: Duration = Duration::from_secs(4);

#[derive(Debug, PartialEq)]
enum Place {
    /// Una página de RustySDR, con el nombre de su ventana.
    Page(String),
    /// Otro sitio.
    Outside,
    /// Lo que arma la propia página, como un archivo para bajar.
    Inside,
}

fn place(base: &Url, url: &Url) -> Place {
    match url.scheme() {
        "http" | "https" if url.origin() == base.origin() => {
            let name: String = url
                .path_segments()
                .and_then(|mut s| s.next())
                .unwrap_or_default()
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect();
            Place::Page(if name.is_empty() { MAIN.into() } else { name })
        }
        "http" | "https" | "mailto" => Place::Outside,
        _ => Place::Inside,
    }
}

/// Trae una ventana al frente.
pub fn show(app: &AppHandle, name: &str) {
    if let Some(w) = app.get_webview_window(name) {
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn open_outside(url: &Url) {
    if let Err(e) = tauri_plugin_opener::open_url(url.as_str(), None::<&str>) {
        tracing::warn!("no se pudo abrir {url} en el navegador: {e}");
    }
}

/// Muestra una página: en su ventana, si ya está abierta, o en una nueva.
pub fn open(app: &AppHandle, base: &Url, url: Url) -> tauri::Result<()> {
    let name = match place(base, &url) {
        Place::Page(name) => name,
        Place::Outside => {
            open_outside(&url);
            return Ok(());
        }
        Place::Inside => return Ok(()),
    };
    if let Some(w) = app.get_webview_window(&name) {
        // Si es la misma página no se vuelve a cargar: puede tener algo sin guardar.
        let bare = url.query().is_none() && url.fragment().is_none();
        if !(bare && w.url().is_ok_and(|u| u.path() == url.path())) {
            w.navigate(url)?;
        }
        show(app, &name);
        return Ok(());
    }

    let builder = WebviewWindowBuilder::new(app, &name, WebviewUrl::External(url))
        .title("RustySDR")
        .inner_size(1280.0, 800.0)
        .min_inner_size(800.0, 500.0)
        .on_document_title_changed(|w, title| {
            let _ = w.set_title(&title);
        })
        .on_navigation({
            let (app, base, name) = (app.clone(), base.clone(), name.clone());
            move |url| match place(&base, url) {
                Place::Outside => {
                    open_outside(url);
                    false
                }
                Place::Page(_) if url.path() == CLOSE => {
                    later(&app, &name, |app, name| close(&app, &name));
                    false
                }
                // Volver al receptor: ya tiene su ventana.
                Place::Page(to) if to == MAIN && name != MAIN => {
                    let (base, url) = (base.clone(), url.clone());
                    later(&app, &name, move |app, name| {
                        let _ = open(&app, &base, url);
                        close(&app, &name);
                    });
                    false
                }
                _ => true,
            }
        })
        .on_new_window({
            let (app, base) = (app.clone(), base.clone());
            move |url, _| {
                let base = base.clone();
                later(&app, "", move |app, _| {
                    if let Err(e) = open(&app, &base, url) {
                        tracing::warn!("no se pudo abrir la ventana: {e}");
                    }
                });
                NewWindowResponse::Deny
            }
        });
    // En Windows el propio visor guarda en Descargas y lo muestra.
    #[cfg(not(windows))]
    let builder = builder.on_download(downloads());
    let window = builder.build()?;

    let asked: Mutex<Option<Instant>> = Mutex::new(None);
    let (w, end) = (window.clone(), base.join(CLOSE).expect("dirección fija"));
    window.on_window_event(move |e| match e {
        // La página avisa antes si se perdería algo.
        WindowEvent::CloseRequested { api, .. } => {
            let before = asked.lock().unwrap().replace(Instant::now());
            if before.is_some_and(|t| t.elapsed() < INSIST) {
                return;
            }
            let ask =
                format!("window.closeWindow ? window.closeWindow() : location.assign('{end}')");
            if w.eval(ask).is_ok() {
                api.prevent_close();
            }
        }
        WindowEvent::Destroyed if w.label() == MAIN => w.app_handle().exit(0),
        _ => {}
    });
    Ok(())
}

fn close(app: &AppHandle, name: &str) {
    if let Some(w) = app.get_webview_window(name) {
        let _ = w.destroy();
    }
}

/// Hace algo con las ventanas fuera del aviso que lo pidió: adentro se trabaría.
fn later(app: &AppHandle, name: &str, f: impl FnOnce(AppHandle, String) + Send + 'static) {
    let (app, name) = (app.clone(), name.to_string());
    std::thread::spawn(move || f(app, name));
}

/// Guarda en Descargas, y al terminar muestra el archivo en su carpeta: el visor no avisa nada.
#[cfg(not(windows))]
fn downloads() -> impl Fn(tauri::Webview, tauri::webview::DownloadEvent<'_>) -> bool + Send + Sync {
    use tauri::webview::DownloadEvent;
    // macOS no dice dónde quedó cada uno: se recuerda.
    let going = Mutex::new(std::collections::HashMap::new());
    move |_, event| {
        match event {
            DownloadEvent::Requested { url, destination } => {
                going.lock().unwrap().insert(url, destination.clone());
            }
            DownloadEvent::Finished { url, success, .. } => {
                let file = going.lock().unwrap().remove(&url);
                if let Some(file) = file.filter(|_| success)
                    && let Err(e) = tauri_plugin_opener::reveal_item_in_dir(&file)
                {
                    tracing::warn!("no se pudo mostrar {}: {e}", file.display());
                }
            }
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_page_has_its_window() {
        let base: Url = "http://127.0.0.1:8073/".parse().unwrap();
        let at = |u: &str| place(&base, &u.parse().unwrap());
        let page = |n: &str| Place::Page(n.into());
        assert_eq!(at("http://127.0.0.1:8073/#freq=7.1"), page(MAIN));
        assert_eq!(at("http://127.0.0.1:8073/?freq=7100000"), page(MAIN));
        assert_eq!(
            at("http://127.0.0.1:8073/settings#general"),
            page("settings")
        );
        assert_eq!(at("http://127.0.0.1:8073/map?call=LU1ABC"), page("map"));
        // Otro puerto u otro equipo no son esta aplicación.
        assert_eq!(at("http://127.0.0.1:80/map"), Place::Outside);
        assert_eq!(at("https://celestrak.org/"), Place::Outside);
        assert_eq!(at("blob:http://127.0.0.1:8073/1234"), Place::Inside);
        assert_eq!(at("about:srcdoc"), Place::Inside);
        assert_eq!(at("file:///C:/Windows"), Place::Inside);
    }
}
