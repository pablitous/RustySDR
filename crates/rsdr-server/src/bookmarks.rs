//! Bookmarks personales: cada usuario guarda los suyos (`bookmarks.json`, junto a `config.toml`).
//! Los ve solo su dueño, salvo los que marca para que los vean todos.

use crate::AppState;
use crate::admin::{Admin, ApiError, bad, internal, session_token, with_lang};
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{delete, get};
use axum::{Json, Router};
use rsdr_core::text;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path as FilePath, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    /// Lo pone el servidor; 0 = nuevo.
    #[serde(default)]
    pub id: u64,
    pub name: String,
    pub freq_hz: u64,
    /// Modo de RustySDR con el que se sintoniza.
    pub mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Lo ven todos, también sin iniciar sesión.
    #[serde(default)]
    pub public: bool,
}

pub type ByUser = BTreeMap<String, Vec<Bookmark>>;

pub struct BookmarkStore {
    path: PathBuf,
    users: Mutex<ByUser>,
}

/// Más que esto es un error, o alguien llenando el disco.
const MAX_PER_USER: usize = 2000;

impl BookmarkStore {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let users = match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_else(|e| {
                // Al guardar se pisaría: queda una copia para poder arreglarlo a mano.
                let copy = path.with_extension("broken.json");
                tracing::error!(
                    "{} está dañado ({e}); queda en {}",
                    path.display(),
                    copy.display()
                );
                let _ = std::fs::copy(&path, copy);
                ByUser::new()
            }),
            Err(_) => ByUser::new(),
        };
        Self {
            path,
            users: Mutex::new(users),
        }
    }

    pub fn path_for(config_path: &FilePath) -> PathBuf {
        config_path
            .parent()
            .unwrap_or(FilePath::new("."))
            .join("bookmarks.json")
    }

    pub fn path(&self) -> &FilePath {
        &self.path
    }

    pub fn export(&self) -> Value {
        json!(*self.users.lock().unwrap())
    }

    /// Reemplaza todo (al restaurar una copia de seguridad).
    pub fn replace(&self, new: ByUser) -> std::io::Result<()> {
        self.change(|users| *users = new)
    }

    pub fn remove_user(&self, user: &str) -> std::io::Result<()> {
        self.change(|users| {
            users.remove(user);
        })
    }

    /// Lo que hay en memoria es siempre lo que quedó en el disco.
    fn change<T>(&self, f: impl FnOnce(&mut ByUser) -> T) -> std::io::Result<T> {
        let mut users = self.users.lock().unwrap();
        let mut new = users.clone();
        let out = f(&mut new);
        if new != *users {
            let json = serde_json::to_string_pretty(&new).expect("serializable");
            crate::auth::write_private(&self.path, json.as_bytes())?;
            *users = new;
        }
        Ok(out)
    }

    /// Los de `user` y los públicos de los demás, por frecuencia.
    fn visible(&self, user: Option<&str>) -> Vec<Value> {
        let users = self.users.lock().unwrap();
        let mut marks: Vec<(&Bookmark, bool)> = users
            .iter()
            .flat_map(|(owner, marks)| {
                let mine = Some(owner.as_str()) == user;
                marks.iter().map(move |m| (m, mine))
            })
            .filter(|(m, mine)| *mine || m.public)
            .collect();
        marks.sort_by_key(|(m, _)| m.freq_hz);
        marks
            .into_iter()
            .map(|(m, mine)| {
                let mut v = json!(m);
                v["mine"] = json!(mine);
                v
            })
            .collect()
    }

    /// Agrega el bookmark, o cambia el que tiene ese `id`. `None` si ya no existe o no entran más.
    fn put(&self, user: &str, mut mark: Bookmark) -> std::io::Result<Option<()>> {
        self.change(|users| {
            let next = 1 + users.values().flatten().map(|m| m.id).max().unwrap_or(0);
            if mark.id != 0 {
                let old = users.get_mut(user)?.iter_mut().find(|m| m.id == mark.id)?;
                *old = mark;
                return Some(());
            }
            let marks = users.entry(user.into()).or_default();
            if marks.len() >= MAX_PER_USER {
                return None;
            }
            mark.id = next;
            marks.push(mark);
            Some(())
        })
    }

    fn delete(&self, user: &str, id: u64) -> std::io::Result<()> {
        self.change(|users| {
            if let Some(marks) = users.get_mut(user) {
                marks.retain(|m| m.id != id);
            }
        })
    }
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v2/bookmarks", get(list).post(save))
        .route("/api/v2/bookmarks/{id}", delete(remove))
        .layer(axum::middleware::from_fn(with_lang))
}

fn answer(app: &AppState, user: Option<&str>) -> Json<Value> {
    Json(json!({ "user": user, "marks": app.bookmarks.visible(user) }))
}

async fn list(State(app): State<Arc<AppState>>, headers: HeaderMap) -> Json<Value> {
    let user = session_token(&headers).and_then(|t| app.sessions.user(&t));
    answer(&app, user.as_deref())
}

async fn save(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Json(mark): Json<Bookmark>,
) -> Result<Json<Value>, ApiError> {
    let mark = check(mark)?;
    app.bookmarks
        .put(&admin.user, mark)
        .map_err(internal)?
        .ok_or_else(|| {
            bad(text!(
                "Ese bookmark ya no existe, o llegaste al máximo de {MAX_PER_USER}.",
                "That bookmark no longer exists, or you reached the maximum of {MAX_PER_USER}."
            ))
        })?;
    Ok(answer(&app, Some(&admin.user)))
}

async fn remove(
    admin: Admin,
    State(app): State<Arc<AppState>>,
    Path(id): Path<u64>,
) -> Result<Json<Value>, ApiError> {
    app.bookmarks.delete(&admin.user, id).map_err(internal)?;
    Ok(answer(&app, Some(&admin.user)))
}

fn check(mut m: Bookmark) -> Result<Bookmark, ApiError> {
    m.name = m.name.trim().to_string();
    m.description = m.description.trim().to_string();
    if m.name.is_empty() || m.name.chars().count() > 60 || m.description.chars().count() > 300 {
        return Err(bad(text!(
            "El nombre tiene que tener entre 1 y 60 letras, y la nota hasta 300.",
            "The name must have 1 to 60 characters, and the note up to 300."
        )));
    }
    if !(1..=100_000_000_000).contains(&m.freq_hz) {
        return Err(bad(text!(
            "La frecuencia no es válida.",
            "The frequency is not valid."
        )));
    }
    let Ok(mode) = m.mode.parse::<crate::decode::ListenMode>() else {
        let mode = &m.mode;
        return Err(bad(text!(
            "modo desconocido: {mode}",
            "unknown mode: {mode}"
        )));
    };
    m.mode = mode.name().into();
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(name: &str, freq_hz: u64, public: bool) -> Bookmark {
        Bookmark {
            id: 0,
            name: name.into(),
            freq_hz,
            mode: "nfm".into(),
            description: String::new(),
            public,
        }
    }

    fn names(s: &BookmarkStore, user: Option<&str>) -> Vec<String> {
        let marks = s.visible(user);
        marks
            .iter()
            .map(|m| m["name"].as_str().unwrap().into())
            .collect()
    }

    #[test]
    fn each_user_sees_their_own_and_the_public_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bookmarks.json");
        let s = BookmarkStore::open(&path);
        let add = |user, m| s.put(user, m).unwrap().unwrap();
        add("ana", mark("Repetidora", 146_940_000, true));
        add("ana", mark("Secreta", 145_000_000, false));
        add("beto", mark("Torre", 118_100_000, false));
        assert_eq!(names(&s, None), ["Repetidora"]);
        assert_eq!(names(&s, Some("ana")), ["Secreta", "Repetidora"]);
        assert_eq!(names(&s, Some("beto")), ["Torre", "Repetidora"]);

        // Nadie cambia ni borra los de otro.
        let mut first = mark("Otro", 1, true);
        first.id = 1;
        assert!(s.put("beto", first.clone()).unwrap().is_none());
        s.delete("beto", 1).unwrap();
        assert_eq!(names(&s, None), ["Repetidora"]);
        add("ana", first);

        // Queda en el disco, y se va con el usuario.
        let s = BookmarkStore::open(&path);
        assert_eq!(names(&s, None), ["Otro"]);
        s.remove_user("ana").unwrap();
        assert!(names(&BookmarkStore::open(&path), Some("ana")).is_empty());
    }

    #[test]
    fn a_damaged_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bookmarks.json");
        std::fs::write(&path, "{mal").unwrap();
        let s = BookmarkStore::open(&path);
        s.put("ana", mark("A", 1, false)).unwrap().unwrap();
        let copy = dir.path().join("bookmarks.broken.json");
        assert_eq!(std::fs::read_to_string(copy).unwrap(), "{mal");
    }

    #[test]
    fn checks_what_arrives() {
        assert!(check(mark("  ", 1, false)).is_err());
        assert!(check(mark("a", 0, false)).is_err());
        let mut odd = mark("a", 1, false);
        odd.mode = "xx".into();
        assert!(check(odd).is_err());
        assert!(check(mark(" a ", 1, false)).is_ok_and(|m| m.name == "a"));
    }
}
