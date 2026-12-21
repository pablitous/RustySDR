//! Último estado de cada receptor (`state.json`, junto a `config.toml`): el perfil elegido y la
//! sintonía de la última persona que lo usó. Quien entra después, o el receptor al reiniciar,
//! arranca desde ahí.

use crate::decode::ListenMode;
use rsdr_dsp::DemodParams;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LastState {
    /// Perfil activo (índice dentro de los perfiles del receptor).
    pub profile: usize,
    /// Nombre del perfil, para no aplicar el estado a otro perfil si se reordenaron.
    #[serde(default)]
    pub profile_name: String,
    /// Última sintonía dentro de ese perfil.
    #[serde(default)]
    pub tuning: Option<Tuning>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tuning {
    pub offset_hz: f64,
    pub mode: String,
    pub low_cut: i32,
    pub high_cut: i32,
    pub squelch_db: Option<f32>,
    /// El squelch sigue solo al ruido.
    #[serde(default)]
    pub squelch_auto: bool,
}

impl Tuning {
    pub fn from_params(p: &DemodParams, mode: ListenMode) -> Self {
        Self {
            offset_hz: p.offset_hz,
            mode: mode.name().into(),
            low_cut: p.low_cut,
            high_cut: p.high_cut,
            squelch_db: p.squelch_db,
            squelch_auto: false,
        }
    }

    pub fn to_params(&self) -> Option<(DemodParams, ListenMode)> {
        let mode: ListenMode = self.mode.parse().ok()?;
        let mut p = crate::listener::params_for(mode);
        p.offset_hz = self.offset_hz;
        if self.low_cut < self.high_cut {
            p.low_cut = self.low_cut;
            p.high_cut = self.high_cut;
        }
        p.squelch_db = self.squelch_db;
        Some((p, mode))
    }
}

#[derive(Default, Serialize, Deserialize)]
struct FileFormat {
    receivers: BTreeMap<String, LastState>,
    /// Perfiles por defecto que esta instalación ya conoce: los que aparezcan después son nuevos.
    /// Falta en las instalaciones anteriores a que se anotara.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_profiles: Option<Vec<String>>,
}

pub struct StateFile {
    path: PathBuf,
    receivers: Mutex<BTreeMap<String, LastState>>,
    default_profiles: Mutex<Option<Vec<String>>>,
    dirty: AtomicBool,
}

impl StateFile {
    /// Lee `state.json`. Si falta o está dañado se empieza de cero (no es información crítica).
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let f = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| match serde_json::from_str::<FileFormat>(&s) {
                Ok(f) => Some(f),
                Err(e) => {
                    tracing::warn!("ignoro {}: {e}", path.display());
                    None
                }
            })
            // La primera vez los perfiles son los que eligió quien instala: nada es nuevo.
            .unwrap_or_else(|| FileFormat {
                default_profiles: Some(rsdr_core::config::default_names()),
                ..Default::default()
            });
        Self {
            path,
            receivers: Mutex::new(f.receivers),
            default_profiles: Mutex::new(f.default_profiles),
            dirty: AtomicBool::new(false),
        }
    }

    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path
            .parent()
            .unwrap_or(Path::new("."))
            .join("state.json")
    }

    /// Los perfiles por defecto que esta instalación ya conoce.
    pub fn known_profiles(&self) -> Vec<String> {
        let known = self.default_profiles.lock().unwrap().clone();
        known.unwrap_or_else(rsdr_core::config::old_default_names)
    }

    /// Anota que los de esta versión ya se conocen.
    pub fn learn_profiles(&self) {
        // Se suman a los anteriores: al volver a una versión vieja no se olvida nada.
        let mut names = self.known_profiles();
        for n in rsdr_core::config::default_names() {
            if !names.contains(&n) {
                names.push(n);
            }
        }
        let mut known = self.default_profiles.lock().unwrap();
        if known.as_ref() != Some(&names) {
            *known = Some(names);
            self.dirty.store(true, Ordering::Relaxed);
        }
    }

    pub fn get(&self, receiver: &str) -> Option<LastState> {
        self.receivers.lock().unwrap().get(receiver).cloned()
    }

    pub fn update(&self, receiver: &str, f: impl FnOnce(&mut LastState)) {
        let mut map = self.receivers.lock().unwrap();
        let entry = map.entry(receiver.to_string()).or_default();
        let before = entry.clone();
        f(entry);
        if *entry != before {
            self.dirty.store(true, Ordering::Relaxed);
        }
    }

    pub fn snapshot(&self) -> serde_json::Value {
        let receivers = self.receivers.lock().unwrap().clone();
        let default_profiles = self.default_profiles.lock().unwrap().clone();
        serde_json::to_value(FileFormat {
            receivers,
            default_profiles,
        })
        .expect("serializable")
    }

    /// Reemplaza todo (al restaurar una copia de seguridad).
    pub fn replace(&self, v: serde_json::Value) -> Result<(), serde_json::Error> {
        let f: FileFormat = serde_json::from_value(v)?;
        *self.receivers.lock().unwrap() = f.receivers;
        *self.default_profiles.lock().unwrap() = f.default_profiles;
        self.dirty.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Escribe el archivo si hubo cambios desde la última vez.
    pub fn save_if_dirty(&self) {
        if !self.dirty.swap(false, Ordering::Relaxed) {
            return;
        }
        let json = serde_json::to_string_pretty(&self.snapshot()).expect("serializable");
        if let Err(e) = crate::auth::write_private(&self.path, json.as_bytes()) {
            tracing::warn!("no se pudo guardar {}: {e}", self.path.display());
            self.dirty.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let s = StateFile::open(&path);
        let ft8: ListenMode = "ft8".parse().unwrap();
        let mut p = crate::listener::params_for(ft8);
        p.offset_hz = 74_000.0;
        p.squelch_db = Some(-60.0);
        s.update("rtl", |st| {
            st.profile = 3;
            st.profile_name = "20 m".into();
            st.tuning = Some(Tuning::from_params(&p, ft8));
        });
        s.save_if_dirty();
        let again = StateFile::open(&path).get("rtl").unwrap();
        assert_eq!(again.profile, 3);
        assert_eq!(again.tuning.unwrap().to_params().unwrap(), (p, ft8));
    }
}
