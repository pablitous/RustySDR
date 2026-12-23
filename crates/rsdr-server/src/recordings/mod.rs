//! Grabaciones hechas en el servidor. Se guardan en `recordings/`, junto a `config.toml`, y todo lo
//! que se sabe de cada una está en su nombre: `20261221-141955_121500000_am_Torre.ogg`. Mientras se
//! graba, el nombre termina en `.part`.

mod api;
mod file;
pub mod recorder;

pub use api::{offered, routes, signed_in};

use crate::decode::images::{parse_stamp, stamp};
use rsdr_core::config::{RecordingFormat, RecordingsConfig};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const PART: &str = ".part";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Recording {
    pub file: String,
    /// Cuándo empieza, en ms desde 1970 (UTC).
    pub time: i64,
    pub freq: u64,
    pub mode: String,
    pub name: String,
    pub seconds: f64,
    pub bytes: u64,
}

pub struct Store {
    dir: PathBuf,
    config: Mutex<RecordingsConfig>,
    /// De la más vieja a la más nueva.
    list: Mutex<Vec<Recording>>,
}

impl Store {
    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path.with_file_name("recordings")
    }

    pub fn open(dir: PathBuf, config: &RecordingsConfig) -> Self {
        let mut list: Vec<Recording> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let path = e.ok()?.path();
                let name = path.file_name()?.to_str()?;
                // Quedó a medias: se cortó la luz o se cerró de golpe. Lo grabado sirve igual.
                if let Some(done) = name.strip_suffix(PART) {
                    let whole = dir.join(done);
                    parse_name(done)?;
                    file::repair(&path)
                        .and_then(|()| std::fs::rename(&path, &whole))
                        .map_err(|e| tracing::warn!("grabación {name}: {e}"))
                        .ok()?;
                    return measure(&whole);
                }
                measure(&path)
            })
            .collect();
        list.sort_by(|a, b| a.file.cmp(&b.file));
        let store = Self {
            dir,
            config: Mutex::new(config.clone()),
            list: Mutex::new(list),
        };
        store.make_room();
        store
    }

    pub fn configure(&self, config: &RecordingsConfig) {
        *self.config.lock().unwrap() = config.clone();
        self.make_room();
    }

    pub fn config(&self) -> RecordingsConfig {
        self.config.lock().unwrap().clone()
    }

    /// De la más nueva a la más vieja.
    pub fn list(&self) -> Vec<Recording> {
        self.list.lock().unwrap().iter().rev().cloned().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.list.lock().unwrap().is_empty()
    }

    /// Dónde está una de la lista; cualquier otro nombre no existe.
    pub fn path(&self, file: &str) -> Option<PathBuf> {
        let known = self.list.lock().unwrap().iter().any(|r| r.file == file);
        known.then(|| self.dir.join(file))
    }

    pub fn remove(&self, files: &[String]) -> std::io::Result<usize> {
        let mut list = self.list.lock().unwrap();
        let mut removed = 0;
        let mut problem = None;
        list.retain(|r| {
            if !files.contains(&r.file) {
                return true;
            }
            match std::fs::remove_file(self.dir.join(&r.file)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    problem = Some(e);
                    true
                }
                _ => {
                    removed += 1;
                    false
                }
            }
        });
        problem.map_or(Ok(removed), Err)
    }

    fn add(&self, r: Recording) {
        let mut list = self.list.lock().unwrap();
        let at = list.partition_point(|x| x.file < r.file);
        list.insert(at, r);
        drop(list);
        self.make_room();
    }

    /// Borra las más viejas hasta entrar en el límite.
    fn make_room(&self) {
        let limit = u64::from(self.config.lock().unwrap().max_mb) * 1_000_000;
        if limit == 0 {
            return;
        }
        let mut list = self.list.lock().unwrap();
        let mut used: u64 = list.iter().map(|r| r.bytes).sum();
        let mut i = 0;
        while used > limit && i < list.len() {
            let path = self.dir.join(&list[i].file);
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!("no se pudo borrar {}: {e}", path.display());
                    i += 1;
                }
                _ => used -= list.remove(i).bytes,
            }
        }
    }
}

/// Qué se graba, para el nombre del archivo.
#[derive(Clone, Debug)]
pub struct Label {
    pub freq: u64,
    pub mode: &'static str,
    pub name: String,
}

/// El nombre que se puede usar en un archivo: letras, números y guiones.
fn plain(name: &str) -> String {
    let words = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());
    let joined = words.collect::<Vec<_>>().join("-");
    joined.chars().take(60).collect()
}

fn file_name(time: i64, label: &Label, format: RecordingFormat) -> String {
    let ext = match format {
        RecordingFormat::Opus => "ogg",
        RecordingFormat::Wav => "wav",
    };
    format!(
        "{}_{}_{}_{}.{ext}",
        stamp(time),
        label.freq,
        label.mode,
        plain(&label.name)
    )
}

/// Todo menos la duración y el tamaño. Solo los nombres que escribe RustySDR.
fn parse_name(file: &str) -> Option<Recording> {
    let (stem, ext) = file.rsplit_once('.')?;
    let mut parts = stem.split('_');
    let (when, freq, mode, name) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let good = parts.next().is_none()
        && matches!(ext, "ogg" | "wav")
        && !mode.is_empty()
        && mode.bytes().all(|b| b.is_ascii_alphanumeric())
        && plain(name) == name;
    good.then_some(())?;
    Some(Recording {
        file: file.into(),
        time: parse_stamp(when)?,
        freq: freq.parse().ok()?,
        mode: mode.into(),
        name: name.replace('-', " "),
        seconds: 0.0,
        bytes: 0,
    })
}

fn measure(path: &Path) -> Option<Recording> {
    let r = parse_name(path.file_name()?.to_str()?)?;
    Some(Recording {
        seconds: file::seconds(path).ok()?,
        bytes: std::fs::metadata(path).ok()?.len(),
        ..r
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recordings::file::Take;
    use std::sync::Arc;

    fn label(name: &str) -> Label {
        Label {
            freq: 121_500_000,
            mode: "am",
            name: name.into(),
        }
    }

    fn config(format: RecordingFormat, max_mb: u32) -> RecordingsConfig {
        RecordingsConfig {
            format,
            max_mb,
            ..Default::default()
        }
    }

    #[test]
    fn names_tell_everything() {
        let name = file_name(
            1_798_208_395_123,
            &label("Torre / Ezeiza_2 ñ"),
            RecordingFormat::Opus,
        );
        assert_eq!(name, "20261225-141955_121500000_am_Torre-Ezeiza-2-ñ.ogg");
        let r = parse_name(&name).unwrap();
        assert_eq!(
            (r.time, r.freq, r.mode.as_str(), r.name.as_str()),
            (1_798_208_395_000, 121_500_000, "am", "Torre Ezeiza 2 ñ")
        );
        for bad in [
            "../20261225-141955_1_am_x.ogg",
            "20261225-141955_1_am_x.ogg.exe",
            "20261225-141955_1_am_x_y.ogg",
            "20261325-141955_1_am_x.ogg",
            "config.toml",
        ] {
            assert_eq!(parse_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn both_formats_keep_the_duration() {
        for format in [RecordingFormat::Opus, RecordingFormat::Wav] {
            for rate in [12_000u32, 48_000] {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("recordings");
                let store = Arc::new(Store::open(path.clone(), &config(format, 100)));
                let mut take = Take::start(&store, &label("x"), 1_000_000_000_000, rate).unwrap();
                // Dos segundos y un poco, que no es un número entero de tramas.
                let pcm = vec![1000; rate as usize / 50];
                for _ in 0..101 {
                    take.push(&pcm).unwrap();
                }
                assert!(store.is_empty(), "todavía se está grabando");
                take.finish();
                let r = &store.list()[0];
                assert!((r.seconds - 2.02).abs() < 0.001, "{format:?} {}", r.seconds);
                assert_eq!(Store::open(path, &config(format, 100)).list(), store.list());
            }
        }
    }

    #[test]
    fn a_power_cut_does_not_lose_the_recording() {
        for format in [RecordingFormat::Opus, RecordingFormat::Wav] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("recordings");
            let store = Arc::new(Store::open(path.clone(), &config(format, 100)));
            let mut take = Take::start(&store, &label("x"), 1_000_000_000_000, 12_000).unwrap();
            for _ in 0..500 {
                take.push(&[1000; 240]).unwrap();
            }
            // Como si el programa hubiera muerto: sin cerrar el archivo.
            take.abandon();
            let again = Store::open(path, &config(format, 100));
            let list = again.list();
            assert_eq!(list.len(), 1);
            // Se puede perder lo último, que no llegó al disco.
            assert!((8.0..=10.0).contains(&list[0].seconds), "{:?}", list[0]);
            assert!(!list[0].file.ends_with(PART));
        }
    }

    #[test]
    fn the_oldest_go_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recordings");
        let store = Arc::new(Store::open(path.clone(), &config(RecordingFormat::Wav, 1)));
        // 480 kB cada una: entran dos.
        for i in 0..4 {
            let time = 1_000_000_000_000 + i * 60_000;
            let mut take = Take::start(&store, &label("x"), time, 12_000).unwrap();
            take.push(&vec![0; 240_000]).unwrap();
            take.finish();
        }
        let times: Vec<i64> = store.list().iter().map(|r| r.time).collect();
        assert_eq!(times, [1_000_000_180_000, 1_000_000_120_000]);
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 2);
        // Sin tocar lo que no es suyo.
        std::fs::write(path.join("notas.txt"), "x").unwrap();
        let first = store.list()[0].file.clone();
        assert_eq!(
            store.remove(&[first.clone(), "notas.txt".into()]).unwrap(),
            1
        );
        assert!(store.path(&first).is_none() && store.path("notas.txt").is_none());
        assert!(path.join("notas.txt").exists());
    }
}
