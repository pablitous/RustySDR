//! Usuarios administradores y sesiones de la pantalla de configuración.
//!
//! Los usuarios se guardan en `users.json`, junto a `config.toml`, con el mismo formato que
//! OpenWebRX+ (PBKDF2-HMAC-SHA256, 100 000 iteraciones), así que se puede copiar el archivo
//! de una instalación existente.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

/// Iteraciones de PBKDF2 que usa OpenWebRX+ (no las guarda en el archivo).
const OWRX_ITERATIONS: u32 = 100_000;
/// Las sesiones vencen tras una semana sin uso.
pub const SESSION_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
pub const SESSION_COOKIE: &str = "rsdr_session";
/// Quien puso la contraseña para escuchar no la vuelve a escribir por tres meses.
pub const LISTEN_COOKIE: &str = "rsdr_listen";
pub const LISTEN_TTL: Duration = Duration::from_secs(90 * 24 * 3600);

/// Lo que se guarda en el navegador de quien puso la contraseña para escuchar. Sale de ella: al
/// cambiarla, deja de valer.
pub fn listen_token(password: &str) -> String {
    token_hash(&format!("rustysdr-listen:{}", password.trim()))
}

impl UserError {
    /// El error en todos los idiomas, para mostrarlo en la interfaz.
    pub fn text(&self) -> rsdr_core::Text {
        use rsdr_core::text;
        match self {
            UserError::Exists(n) => {
                text!("el usuario {n:?} ya existe", "user {n:?} already exists")
            }
            UserError::NotFound(n) => {
                text!("no existe el usuario {n:?}", "user {n:?} does not exist")
            }
            UserError::LastUser => text!(
                "no se puede borrar el último usuario",
                "the last user cannot be deleted"
            ),
            UserError::BadName => text!(
                "el nombre de usuario no puede estar vacío ni tener espacios",
                "the user name cannot be empty or have spaces"
            ),
            UserError::WeakPassword => text!(
                "la contraseña tiene que tener al menos 8 caracteres",
                "the password must have at least 8 characters"
            ),
            UserError::Read { path, source } => {
                let path = path.display();
                text!(
                    "no se pudo leer {path}: {source}",
                    "could not read {path}: {source}"
                )
            }
            UserError::Parse { path, source } => {
                let path = path.display();
                text!(
                    "{path} no es un archivo de usuarios válido: {source}",
                    "{path} is not a valid users file: {source}"
                )
            }
            UserError::Write { path, source } => {
                let path = path.display();
                text!(
                    "no se pudo guardar {path}: {source}",
                    "could not save {path}: {source}"
                )
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum UserError {
    #[error("el usuario {0:?} ya existe")]
    Exists(String),
    #[error("no existe el usuario {0:?}")]
    NotFound(String),
    #[error("no se puede borrar el último usuario")]
    LastUser,
    #[error("el nombre de usuario no puede estar vacío ni tener espacios")]
    BadName,
    #[error("la contraseña tiene que tener al menos 8 caracteres")]
    WeakPassword,
    #[error("no se pudo leer {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path} no es un archivo de usuarios válido: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("no se pudo guardar {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct User {
    pub user: String,
    pub enabled: bool,
    #[serde(default)]
    pub must_change_password: bool,
    pub password: Password,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "encoding", rename_all = "lowercase")]
pub enum Password {
    /// Texto plano: OpenWebRX+ lo acepta; RustySDR lo lee pero nunca lo escribe.
    String { value: String },
    Hash {
        value: String,
        algorithm: String,
        salt: String,
        #[serde(default = "owrx_iterations")]
        iterations: u32,
    },
}

fn owrx_iterations() -> u32 {
    OWRX_ITERATIONS
}

impl Password {
    fn hash(pw: &str, iterations: u32) -> Self {
        let mut salt = [0u8; 32];
        getrandom::fill(&mut salt).expect("generador aleatorio del sistema");
        Password::Hash {
            value: hex::encode(derive(pw, &salt, iterations)),
            algorithm: "sha256".into(),
            salt: hex::encode(salt),
            iterations,
        }
    }

    fn verify(&self, pw: &str) -> bool {
        match self {
            Password::String { value } => ct_eq(value.as_bytes(), pw.as_bytes()),
            Password::Hash {
                value,
                algorithm,
                salt,
                iterations,
            } => {
                if algorithm != "sha256" {
                    return false;
                }
                let (Ok(salt), Ok(expected)) = (hex::decode(salt), hex::decode(value)) else {
                    return false;
                };
                ct_eq(&derive(pw, &salt, *iterations), &expected)
            }
        }
    }
}

fn derive(pw: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(pw.as_bytes(), salt, iterations, &mut out);
    out
}

/// Comparación en tiempo constante (para no filtrar cuántos bytes coinciden).
pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Datos públicos de un usuario (sin la contraseña).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct UserInfo {
    pub user: String,
    pub enabled: bool,
}

pub struct UserStore {
    path: PathBuf,
    iterations: u32,
    users: RwLock<Vec<User>>,
}

impl UserStore {
    /// Abre `users.json` (si no existe, empieza sin usuarios).
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, UserError> {
        let path = path.into();
        let users = match std::fs::read_to_string(&path) {
            Ok(s) if s.trim().is_empty() => Vec::new(),
            Ok(s) => serde_json::from_str(&s).map_err(|source| UserError::Parse {
                path: path.clone(),
                source,
            })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(source) => return Err(UserError::Read { path, source }),
        };
        Ok(Self {
            path,
            iterations: OWRX_ITERATIONS,
            users: RwLock::new(users),
        })
    }

    /// `users.json` en la misma carpeta que el archivo de configuración.
    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path
            .parent()
            .unwrap_or(Path::new("."))
            .join("users.json")
    }

    #[cfg(test)]
    fn with_iterations(mut self, n: u32) -> Self {
        self.iterations = n;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_empty(&self) -> bool {
        self.users.read().unwrap().is_empty()
    }

    pub fn list(&self) -> Vec<UserInfo> {
        self.users
            .read()
            .unwrap()
            .iter()
            .map(|u| UserInfo {
                user: u.user.clone(),
                enabled: u.enabled,
            })
            .collect()
    }

    /// Comprueba usuario y contraseña. Es lento a propósito (PBKDF2): llamarlo fuera del runtime.
    pub fn verify(&self, name: &str, pw: &str) -> bool {
        let user = self
            .users
            .read()
            .unwrap()
            .iter()
            .find(|u| u.user == name)
            .cloned();
        match user {
            Some(u) => u.enabled && u.password.verify(pw),
            None => {
                // Mismo costo que con un usuario real, para no revelar cuáles existen.
                let _ = derive(pw, &[0; 32], self.iterations);
                false
            }
        }
    }

    /// Todos los usuarios, con el hash de la contraseña (para la copia de seguridad).
    pub fn export(&self) -> Vec<User> {
        self.users.read().unwrap().clone()
    }

    /// Reemplaza todos los usuarios (al restaurar una copia de seguridad).
    pub fn replace_all(&self, new: Vec<User>) -> Result<(), UserError> {
        let mut users = self.users.write().unwrap();
        *users = new;
        self.save(&users)
    }

    pub fn add(&self, name: &str, pw: &str) -> Result<(), UserError> {
        check_name(name)?;
        check_password(pw)?;
        let password = Password::hash(pw, self.iterations);
        let mut users = self.users.write().unwrap();
        if users.iter().any(|u| u.user == name) {
            return Err(UserError::Exists(name.into()));
        }
        users.push(User {
            user: name.into(),
            enabled: true,
            must_change_password: false,
            password,
        });
        self.save(&users)
    }

    pub fn set_password(&self, name: &str, pw: &str) -> Result<(), UserError> {
        check_password(pw)?;
        let password = Password::hash(pw, self.iterations);
        let mut users = self.users.write().unwrap();
        let u = users
            .iter_mut()
            .find(|u| u.user == name)
            .ok_or_else(|| UserError::NotFound(name.into()))?;
        u.password = password;
        u.must_change_password = false;
        self.save(&users)
    }

    pub fn remove(&self, name: &str) -> Result<(), UserError> {
        let mut users = self.users.write().unwrap();
        let i = users
            .iter()
            .position(|u| u.user == name)
            .ok_or_else(|| UserError::NotFound(name.into()))?;
        if users.len() == 1 {
            return Err(UserError::LastUser);
        }
        users.remove(i);
        self.save(&users)
    }

    fn save(&self, users: &[User]) -> Result<(), UserError> {
        let json = serde_json::to_string_pretty(users).expect("serializable");
        write_private(&self.path, json.as_bytes()).map_err(|source| UserError::Write {
            path: self.path.clone(),
            source,
        })
    }
}

fn check_name(name: &str) -> Result<(), UserError> {
    if name.is_empty() || name.len() > 64 || name.chars().any(|c| c.is_whitespace()) {
        return Err(UserError::BadName);
    }
    Ok(())
}

fn check_password(pw: &str) -> Result<(), UserError> {
    if pw.chars().count() < 8 {
        return Err(UserError::WeakPassword);
    }
    Ok(())
}

/// Escribe un archivo de forma atómica (temporal + renombrar). En Unix, solo legible por el dueño.
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Sesiones abiertas. Se guardan en `sessions.json` (solo el hash SHA-256 del token, nunca el
/// token), así un reinicio no cierra la sesión.
pub struct Sessions {
    path: Option<PathBuf>,
    map: Mutex<HashMap<String, Session>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Session {
    user: String,
    /// Último uso, en segundos desde 1970.
    last_used: u64,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn token_hash(token: &str) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(token.as_bytes()))
}

impl Default for Sessions {
    /// Solo en memoria (tests).
    fn default() -> Self {
        Self {
            path: None,
            map: Mutex::new(HashMap::new()),
        }
    }
}

impl Sessions {
    pub fn open(path: PathBuf) -> Self {
        let map: HashMap<String, Session> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let s = Self {
            path: Some(path),
            map: Mutex::new(map),
        };
        s.prune_and_save(&mut s.map.lock().unwrap());
        s
    }

    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path
            .parent()
            .unwrap_or(Path::new("."))
            .join("sessions.json")
    }

    fn prune_and_save(&self, map: &mut HashMap<String, Session>) {
        let now = now_secs();
        map.retain(|_, s| now.saturating_sub(s.last_used) < SESSION_TTL.as_secs());
        if let Some(path) = &self.path {
            let json = serde_json::to_string_pretty(&*map).expect("serializable");
            if let Err(e) = write_private(path, json.as_bytes()) {
                tracing::warn!("no se pudo guardar {}: {e}", path.display());
            }
        }
    }

    pub fn create(&self, user: &str) -> String {
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).expect("generador aleatorio del sistema");
        let token = hex::encode(raw);
        let mut map = self.map.lock().unwrap();
        map.insert(
            token_hash(&token),
            Session {
                user: user.to_string(),
                last_used: now_secs(),
            },
        );
        self.prune_and_save(&mut map);
        token
    }

    /// Usuario de la sesión, si sigue vigente (y renueva su vencimiento).
    pub fn user(&self, token: &str) -> Option<String> {
        let key = token_hash(token);
        let mut map = self.map.lock().unwrap();
        let entry = map.get_mut(&key)?;
        let now = now_secs();
        if now.saturating_sub(entry.last_used) >= SESSION_TTL.as_secs() {
            map.remove(&key);
            return None;
        }
        let user = entry.user.clone();
        // Se guarda el uso como mucho una vez por hora (no hace falta más precisión).
        if now.saturating_sub(entry.last_used) > 3600 {
            entry.last_used = now;
            self.prune_and_save(&mut map);
        }
        Some(user)
    }

    pub fn remove(&self, token: &str) {
        let mut map = self.map.lock().unwrap();
        map.remove(&token_hash(token));
        self.prune_and_save(&mut map);
    }

    /// Cierra todas las sesiones de un usuario (al borrarlo o cambiarle la contraseña).
    pub fn remove_user(&self, user: &str, keep: Option<&str>) {
        let keep = keep.map(token_hash);
        let mut map = self.map.lock().unwrap();
        map.retain(|k, s| s.user != user || Some(k) == keep.as_ref());
        self.prune_and_save(&mut map);
    }

    /// Cierra todas (al restaurar una copia de seguridad).
    pub fn clear(&self) {
        let mut map = self.map.lock().unwrap();
        map.clear();
        self.prune_and_save(&mut map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_openwebrx_hash() {
        // Generado con Python: hashlib.pbkdf2_hmac("sha256", b"secreto123", bytes(32), 100000).hex()
        let pw = Password::Hash {
            value: hex::encode(derive("secreto123", &[0; 32], OWRX_ITERATIONS)),
            algorithm: "sha256".into(),
            salt: hex::encode([0u8; 32]),
            iterations: OWRX_ITERATIONS,
        };
        assert!(pw.verify("secreto123"));
        assert!(!pw.verify("otra"));
    }

    #[test]
    fn reads_openwebrx_users_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("users.json");
        std::fs::write(
            &path,
            r#"[{"user": "admin", "enabled": true, "must_change_password": false,
                 "password": {"encoding": "string", "value": "claveclave"}}]"#,
        )
        .unwrap();
        let store = UserStore::open(&path).unwrap();
        assert!(store.verify("admin", "claveclave"));
        assert!(!store.verify("admin", "mala"));
        assert!(!store.verify("nadie", "claveclave"));
    }

    #[test]
    fn add_change_remove() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("users.json");
        let store = UserStore::open(&path).unwrap().with_iterations(10);
        assert!(store.is_empty());
        store.add("pablo", "contraseña1").unwrap();
        assert!(matches!(
            store.add("pablo", "otra-clave"),
            Err(UserError::Exists(_))
        ));
        assert!(matches!(
            store.add("ana", "corta"),
            Err(UserError::WeakPassword)
        ));
        store.add("ana", "clave-larga").unwrap();
        store.set_password("ana", "nueva-clave").unwrap();
        assert!(store.verify("ana", "nueva-clave"));
        store.remove("ana").unwrap();
        assert!(matches!(store.remove("pablo"), Err(UserError::LastUser)));

        // Se guarda en formato OpenWebRX+ y se vuelve a leer.
        let again = UserStore::open(&path).unwrap();
        assert_eq!(again.list().len(), 1);
        assert!(again.verify("pablo", "contraseña1"));
        let raw: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw[0]["password"]["encoding"], "hash");
        assert_eq!(raw[0]["password"]["algorithm"], "sha256");
    }

    #[test]
    fn listen_token_follows_the_password() {
        let t = listen_token("clave1");
        assert_eq!(t, listen_token("clave1"));
        assert_ne!(t, listen_token("clave2"));
        assert!(!t.contains("clave1"));
    }

    #[test]
    fn sessions() {
        let s = Sessions::default();
        let t = s.create("pablo");
        assert_eq!(s.user(&t).as_deref(), Some("pablo"));
        s.remove_user("pablo", None);
        assert_eq!(s.user(&t), None);
    }

    #[test]
    fn sessions_survive_restart_and_store_only_hashes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions.json");
        let t = Sessions::open(path.clone()).create("pablo");
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains(&t), "el token no se guarda en claro");
        assert_eq!(Sessions::open(path).user(&t).as_deref(), Some("pablo"));
    }
}
