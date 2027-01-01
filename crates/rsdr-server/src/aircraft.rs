//! Qué avión tiene cada código SELCAL.
//!
//! La lista base es la de [HFAero](https://github.com/HFAero/HFAero-SELCAL-Database-Releases). No
//! tiene una licencia que permita repartirla con RustySDR: cada servidor la baja de ahí la primera
//! vez que alguien usa SELCAL, y después la actualiza una vez por semana. Queda en
//! `selcal-base.csv`, junto a `config.toml`. Quien administra puede cargar además una propia (`selcal.csv`), que se suma a la
//! base o la reemplaza.

use crate::AppState;
use crate::admin::{Admin, ApiError, bad, internal, with_lang};
use crate::auth::write_private;
use crate::decode::report::Notice;
use crate::decode::selcal;
use crate::decode::wsjt::now_ms;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use rsdr_core::{Text, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LATEST: &str =
    "https://api.github.com/repos/HFAero/HFAero-SELCAL-Database-Releases/releases/latest";
/// De dónde puede venir el archivo.
const FILES: &str = "https://github.com/HFAero/";
const MAX_SIZE: u64 = 8 * 1024 * 1024;
const KEEP: i64 = 7 * 86_400_000;
/// Cada cuánto se mira si ya toca actualizarla.
const CHECK: Duration = Duration::from_secs(3600);
/// Si no se pudo bajar, cuánto esperar para probar de nuevo.
const RETRY: i64 = 10 * 60_000;
/// Aviones que se muestran de un mismo código.
const SHOWN: usize = 8;

#[derive(Clone, Debug, PartialEq)]
struct Aircraft {
    /// Como lo escribe el decodificador: `AB-CD`.
    code: String,
    registration: String,
    /// Tipo y aerolínea; pueden faltar.
    kind: String,
    operator: String,
}

impl Aircraft {
    /// La matrícula sin guiones ni mayúsculas, para comparar.
    fn key(&self) -> String {
        let letters = self.registration.chars().filter(|c| c.is_alphanumeric());
        letters.collect::<String>().to_uppercase()
    }

    fn describe(&self) -> String {
        [&self.registration, &self.kind, &self.operator]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// Qué hacer con la lista propia.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Use {
    /// Se suma a la base. Si un avión está en las dos, vale la propia.
    #[default]
    Add,
    /// La base no se usa.
    Replace,
}

/// La lista propia como va en la copia de seguridad.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Own {
    pub mode: Use,
    pub csv: String,
}

#[derive(Default)]
struct Lists {
    /// Cuándo se bajó, y los aviones.
    base: Option<(i64, Vec<Aircraft>)>,
    own: Option<(Own, Vec<Aircraft>)>,
    by_code: HashMap<String, Vec<Aircraft>>,
    /// Cuándo falló la última bajada.
    failed: i64,
}

impl Lists {
    fn index(&mut self) {
        let own = self.own.as_ref().map_or(&[][..], |(_, list)| list);
        let replaced = self.replaced();
        let mine: HashSet<String> = own.iter().map(Aircraft::key).collect();
        let base = self.base.as_ref().filter(|_| !replaced);
        let base = base.map_or(&[][..], |(_, list)| list);
        let base = base.iter().filter(|a| !mine.contains(&a.key()));
        let mut by_code: HashMap<String, Vec<Aircraft>> = HashMap::new();
        for a in own.iter().chain(base) {
            by_code.entry(a.code.clone()).or_default().push(a.clone());
        }
        self.by_code = by_code;
    }

    fn replaced(&self) -> bool {
        self.own
            .as_ref()
            .is_some_and(|(o, _)| o.mode == Use::Replace)
    }
}

pub struct AircraftList {
    base_path: PathBuf,
    own_path: PathBuf,
    lists: Mutex<Lists>,
    /// Se está bajando la base.
    downloading: Mutex<()>,
}

impl AircraftList {
    pub fn open(config_path: &Path) -> Self {
        let base_path = config_path.with_file_name("selcal-base.csv");
        let own_path = config_path.with_file_name("selcal.csv");
        let read = |p: &Path| std::fs::read(p).ok().map(|b| decode(&b));
        let mut lists = Lists {
            base: read(&base_path).and_then(|s| {
                let fetched = s.lines().next()?.strip_prefix("# ")?.trim().parse().ok()?;
                Some((fetched, parse(&s).0))
            }),
            // Un archivo puesto a mano, sin la primera línea, se suma a la base.
            own: read(&own_path).map(|s| {
                let (mode, csv) = match s.split_once('\n') {
                    Some((head, rest)) if head.trim() == "# replace" => (Use::Replace, rest),
                    Some((head, rest)) if head.trim() == "# add" => (Use::Add, rest),
                    _ => (Use::Add, s.as_str()),
                };
                let list = parse(csv).0;
                let csv = csv.to_string();
                (Own { mode, csv }, list)
            }),
            ..Default::default()
        };
        lists.index();
        Self {
            base_path,
            own_path,
            lists: Mutex::new(lists),
            downloading: Mutex::new(()),
        }
    }

    /// Le agrega a un aviso los aviones que tienen ese código.
    pub fn identify(&self, code: &str, notice: &mut Notice) {
        let lists = self.lists.lock().unwrap();
        let Some(found) = lists.by_code.get(code) else {
            return;
        };
        // Un mismo código lo pueden tener varios aviones.
        let several = found.len() > 1;
        for a in found.iter().take(SHOWN) {
            let name = if several {
                text!("Posible avión", "Possible aircraft")
            } else {
                text!("Avión", "Aircraft")
            };
            notice.field(name, Text::same(a.describe()));
        }
        let more = found.len().saturating_sub(SHOWN);
        if more > 0 {
            notice.field(text!("Y otros", "And others"), Text::same(more.to_string()));
        }
    }

    /// Si la base falta o es vieja, la baja sin hacer esperar a nadie.
    pub fn refresh(self: &Arc<Self>) {
        let now = now_ms();
        {
            let l = self.lists.lock().unwrap();
            let fresh = l.base.as_ref().is_some_and(|(at, _)| now - at < KEEP);
            if fresh || l.replaced() || now - l.failed < RETRY {
                return;
            }
        }
        let list = self.clone();
        std::thread::spawn(move || {
            // Si ya se está bajando, alcanza con esa.
            let Ok(_busy) = list.downloading.try_lock() else {
                return;
            };
            if let Err(e) = list.download() {
                tracing::warn!("no se pudo bajar la lista de aviones por SELCAL: {e:#}");
            }
        });
    }

    /// Mantiene la base al día. Si nadie usó SELCAL todavía, no baja nada.
    pub async fn keep_fresh(self: Arc<Self>) {
        let mut tick = tokio::time::interval(CHECK);
        loop {
            tick.tick().await;
            let used = self.lists.lock().unwrap().base.is_some();
            if used {
                self.refresh();
            }
        }
    }

    fn download(&self) -> anyhow::Result<()> {
        let result = fetch().and_then(|csv| self.set_base(&csv, now_ms()));
        if result.is_err() {
            self.lists.lock().unwrap().failed = now_ms();
        }
        result
    }

    fn set_base(&self, csv: &str, now: i64) -> anyhow::Result<()> {
        let list = parse(csv).0;
        anyhow::ensure!(!list.is_empty(), "formato desconocido");
        tracing::info!("aviones por SELCAL: {} en la lista base", list.len());
        if let Err(e) = write_private(&self.base_path, format!("# {now}\n{csv}").as_bytes()) {
            tracing::warn!("no se pudo guardar {}: {e}", self.base_path.display());
        }
        let mut l = self.lists.lock().unwrap();
        l.base = Some((now, list));
        l.index();
        Ok(())
    }

    /// Guarda la lista propia. Devuelve las líneas que no se entendieron.
    pub fn set_own(&self, own: Own) -> Result<Vec<usize>, ApiError> {
        let (list, skipped) = parse(&own.csv);
        if list.is_empty() {
            return Err(bad(text!(
                "No hay ningún avión en ese archivo. Cada línea lleva el código SELCAL y la matrícula, separados por coma.",
                "There are no aircraft in that file. Each line has the SELCAL code and the registration, separated by a comma."
            )));
        }
        let head = match own.mode {
            Use::Add => "# add",
            Use::Replace => "# replace",
        };
        let mut l = self.lists.lock().unwrap();
        write_private(&self.own_path, format!("{head}\n{}", own.csv).as_bytes())
            .map_err(internal)?;
        l.own = Some((own, list));
        l.index();
        Ok(skipped)
    }

    /// Cambia si la lista propia se suma o reemplaza, sin cargarla de nuevo.
    fn set_mode(&self, mode: Use) -> Result<(), ApiError> {
        let Some(own) = self.own() else {
            return Err(bad(text!(
                "No hay una lista propia cargada.",
                "There is no list of your own loaded."
            )));
        };
        self.set_own(Own { mode, ..own }).map(|_| ())
    }

    pub fn remove_own(&self) -> std::io::Result<()> {
        let mut l = self.lists.lock().unwrap();
        match std::fs::remove_file(&self.own_path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        l.own = None;
        l.index();
        Ok(())
    }

    pub fn own(&self) -> Option<Own> {
        let l = self.lists.lock().unwrap();
        l.own.as_ref().map(|(o, _)| o.clone())
    }

    fn status(&self, skipped: &[usize]) -> Json<Value> {
        let l = self.lists.lock().unwrap();
        Json(json!({
            "base": l.base.as_ref().map(|(at, list)| json!({ "aircraft": list.len(), "fetched": at })),
            "own": l.own.as_ref().map(|(o, list)| json!({ "aircraft": list.len(), "mode": o.mode })),
            "skipped": skipped,
        }))
    }
}

/// UTF-8, o Latin-1 si no lo es (lo que guardan algunas planillas).
fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.into(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Lee `código, matrícula, tipo, aerolínea`, separados por coma, punto y coma o tabulación.
/// Devuelve los aviones y los números de las líneas que no se entendieron.
fn parse(csv: &str) -> (Vec<Aircraft>, Vec<usize>) {
    let (mut list, mut skipped) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    let mut first = true;
    for (i, line) in csv.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim_end();
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let title = std::mem::take(&mut first);
        // El que aparece antes: los otros pueden ser parte de un nombre.
        let separator = line.chars().find(|c| matches!(c, ',' | ';' | '\t'));
        let mut fields = split(line, separator.unwrap_or(',')).into_iter();
        let mut next = || fields.next().unwrap_or_default();
        let (code, registration) = (selcal::normalize(&next()), next());
        match code {
            Some(code) if !registration.is_empty() => {
                let (kind, operator) = (next(), next());
                let a = Aircraft {
                    code,
                    registration,
                    kind,
                    operator,
                };
                if seen.insert((a.code.clone(), a.key())) {
                    list.push(a);
                }
            }
            // Los títulos de las columnas.
            None if title => {}
            _ => skipped.push(i + 1),
        }
    }
    (list, skipped)
}

/// Los campos de una línea; los que van entre comillas pueden tener el separador adentro.
fn split(line: &str, separator: char) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let field = fields.last_mut().expect("siempre hay uno");
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' if quoted || field.trim().is_empty() => quoted = !quoted,
            c if c == separator && !quoted => fields.push(String::new()),
            c => field.push(c),
        }
    }
    fields.iter().map(|f| f.trim().to_string()).collect()
}

/// Baja la última versión de la lista base. Bloquea: va en un hilo aparte.
fn fetch() -> anyhow::Result<String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .https_only(true)
        .user_agent(crate::http::SOFTWARE)
        .build()
        .into();
    let get = |url: &str| -> anyhow::Result<Vec<u8>> {
        let mut answer = agent.get(url).call()?;
        Ok(answer
            .body_mut()
            .with_config()
            .limit(MAX_SIZE)
            .read_to_vec()?)
    };
    let release: Value = serde_json::from_slice(&get(LATEST)?)?;
    let url = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["browser_download_url"].as_str())
        .find(|u| u.starts_with(FILES) && u.to_lowercase().ends_with(".zip"))
        .ok_or_else(|| anyhow::anyhow!("la última versión no trae la lista"))?;
    unzip(&get(url)?)
}

/// El primer archivo de texto que haya adentro.
fn unzip(data: &[u8]) -> anyhow::Result<String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(data))?;
    let listed = |n: &str| {
        let n = n.to_lowercase();
        n.ends_with(".txt") || n.ends_with(".csv")
    };
    let mut text = Vec::new();
    for i in 0..zip.len() {
        let file = zip.by_index(i)?;
        if file.name().is_ok_and(|n| listed(&n)) {
            file.take(MAX_SIZE).read_to_end(&mut text)?;
            return Ok(decode(&text));
        }
    }
    anyhow::bail!("el archivo no trae la lista")
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v2/admin/selcal", get(view).post(load).delete(remove))
        .route("/api/v2/admin/selcal/download", post(download))
        .layer(DefaultBodyLimit::max(MAX_SIZE as usize))
        .layer(axum::middleware::from_fn(with_lang))
}

async fn view(_: Admin, State(app): State<Arc<AppState>>) -> Json<Value> {
    app.aircraft.status(&[])
}

#[derive(Deserialize)]
struct Load {
    mode: Use,
    /// Sin esto, solo cambia cómo se usa la que ya está.
    csv: Option<String>,
}

async fn load(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Json(l): Json<Load>,
) -> Result<Json<Value>, ApiError> {
    let mode = l.mode;
    let skipped = match l.csv {
        Some(csv) => app.aircraft.set_own(Own { mode, csv })?,
        None => app.aircraft.set_mode(mode).map(|_| Vec::new())?,
    };
    tracing::info!("{} cambió la lista de aviones por SELCAL", admin.user);
    Ok(app.aircraft.status(&skipped))
}

async fn remove(admin: Admin, State(app): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    app.aircraft.remove_own().map_err(internal)?;
    tracing::info!("{} quitó la lista propia de aviones por SELCAL", admin.user);
    Ok(app.aircraft.status(&[]))
}

/// Baja la lista base ahora, y espera a que termine.
async fn download(_: Admin, State(app): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let list = app.aircraft.clone();
    tokio::task::spawn_blocking(move || {
        let _busy = list.downloading.lock().unwrap();
        list.download()
    })
    .await
    .map_err(internal)?
    .map_err(|e| {
        ApiError(
            StatusCode::BAD_GATEWAY,
            text!(
                "no se pudo bajar la lista base ({e})",
                "could not download the base list ({e})"
            ),
        )
    })?;
    Ok(app.aircraft.status(&[]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "ABCD\tN1\tB772\tUAL\r\nABCD\tN2\tA333\tDAL\r\n2489\tVH-OGA\tA21N\tQFA\r\n";

    fn shown(list: &AircraftList, code: &str) -> Vec<String> {
        let mut n = Notice::default();
        list.identify(code, &mut n);
        n.report
            .fields
            .into_iter()
            .map(|f| format!("{}: {}", f.0.en, f.1.en))
            .collect()
    }

    fn own(mode: Use, csv: &str) -> Own {
        Own {
            mode,
            csv: csv.into(),
        }
    }

    #[test]
    fn reads_the_usual_formats() {
        let (list, skipped) = parse(
            "\u{feff}selcal;registration;type;airline\nba-dc; N1 ;B772;\"Uno; dos\"\n\n# nota\nEF-GH,N2\nABCD,\nAAAA,N3\nABCD;n-1;otro\n",
        );
        let all: Vec<_> = list
            .iter()
            .map(|a| (a.code.as_str(), a.describe()))
            .collect();
        assert_eq!(
            all,
            [
                ("AB-CD", "N1 · B772 · Uno; dos".into()),
                ("EF-GH", "N2".into())
            ]
        );
        // Sin matrícula, y un código con letras repetidas.
        assert_eq!(skipped, [6, 7]);
    }

    #[test]
    fn own_list_adds_or_replaces_and_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        let list = AircraftList::open(&config);
        assert!(shown(&list, "AB-CD").is_empty());
        list.set_base(BASE, 5).unwrap();
        assert_eq!(
            shown(&list, "AB-CD"),
            [
                "Possible aircraft: N1 · B772 · UAL",
                "Possible aircraft: N2 · A333 · DAL"
            ]
        );
        assert_eq!(shown(&list, "24-89"), ["Aircraft: VH-OGA · A21N · QFA"]);

        // N1 cambió de código: el de la base ya no vale.
        list.set_own(own(Use::Add, "EFGH,N-1,B772")).unwrap();
        let list = AircraftList::open(&config);
        assert_eq!(shown(&list, "EF-GH"), ["Aircraft: N-1 · B772"]);
        assert_eq!(shown(&list, "AB-CD"), ["Aircraft: N2 · A333 · DAL"]);

        list.set_mode(Use::Replace).unwrap();
        let list = AircraftList::open(&config);
        assert!(shown(&list, "AB-CD").is_empty());
        assert_eq!(list.own(), Some(own(Use::Replace, "EFGH,N-1,B772")));

        // Un archivo que no sirve no pisa al que está.
        assert!(list.set_own(own(Use::Add, "hola")).is_err());
        assert_eq!(shown(&list, "EF-GH").len(), 1);

        list.remove_own().unwrap();
        let list = AircraftList::open(&config);
        assert_eq!(list.own(), None);
        assert_eq!(shown(&list, "AB-CD").len(), 2);
    }

    #[test]
    #[ignore = "necesita internet"]
    fn real_list() {
        let dir = tempfile::tempdir().unwrap();
        let list = AircraftList::open(&dir.path().join("config.toml"));
        list.download().unwrap();
        let (all, skipped) = parse(&std::fs::read_to_string(&list.base_path).unwrap());
        println!(
            "{} aviones, {} líneas sin entender: {skipped:?}",
            all.len(),
            skipped.len()
        );
        assert!(all.len() > 4000 && skipped.len() < 50);
        assert_eq!(shown(&list, "24-89"), ["Aircraft: VH-OGA · A21N · QFA"]);
    }
}
