//! Imágenes recibidas (SSTV). Se guardan como PNG en `images/`, junto a `config.toml`, y todo lo
//! que se sabe de cada una está en su nombre: `20261221-141955_14230000_Martin-M1.png`.

use anyhow::Context as _;
use rsdr_core::protocol::ImageInfo;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Imágenes que se conservan; al pasarse se borran las más viejas.
const MAX_IMAGES: usize = 500;
/// Dos oyentes en la misma frecuencia reciben la misma imagen con pocos segundos de diferencia.
const SAME_MS: i64 = 10_000;

pub struct ImageStore {
    dir: PathBuf,
    /// De la más vieja a la más nueva.
    images: Mutex<Vec<ImageInfo>>,
}

impl ImageStore {
    pub fn path_for(config_path: &Path) -> PathBuf {
        config_path.with_file_name("images")
    }

    pub fn open(dir: PathBuf) -> Self {
        let mut images: Vec<ImageInfo> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .filter_map(|e| parse_name(e.ok()?.file_name().to_str()?))
            .collect();
        images.sort_by(|a, b| a.file.cmp(&b.file));
        Self {
            dir,
            images: Mutex::new(images),
        }
    }

    /// De la más nueva a la más vieja.
    pub fn list(&self) -> Vec<ImageInfo> {
        self.images.lock().unwrap().iter().rev().cloned().collect()
    }

    /// Una imagen de la lista; cualquier otro nombre no existe.
    pub fn read(&self, file: &str) -> Option<Vec<u8>> {
        let known = self.images.lock().unwrap().iter().any(|i| i.file == file);
        known
            .then(|| std::fs::read(self.dir.join(file)).ok())
            .flatten()
    }

    /// Guarda la imagen y devuelve su ficha, o la de la misma imagen recibida por otro oyente.
    pub fn save(
        &self,
        info: ImageInfo,
        rgb: &[u8],
        width: usize,
        height: usize,
    ) -> anyhow::Result<ImageInfo> {
        let mut images = self.images.lock().unwrap();
        let same = |i: &&ImageInfo| {
            i.format == info.format
                && i.freq.abs_diff(info.freq) < 1000
                && (i.time - info.time).abs() < SAME_MS
        };
        if let Some(i) = images.iter().rev().find(same) {
            return Ok(i.clone());
        }
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("no se pudo crear {}", self.dir.display()))?;
        std::fs::write(self.dir.join(&info.file), png(rgb, width, height)?)?;
        images.push(info.clone());
        while images.len() > MAX_IMAGES {
            let old = images.remove(0);
            let _ = std::fs::remove_file(self.dir.join(old.file));
        }
        Ok(info)
    }
}

pub fn png(rgb: &[u8], width: usize, height: usize) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(rgb)?;
    Ok(out)
}

/// Ficha de una imagen recibida en `time` (ms desde 1970, UTC).
pub fn new_info(time: i64, freq: u64, format: &str) -> ImageInfo {
    let file = format!("{}_{freq}_{}.png", stamp(time), format.replace(' ', "-"));
    ImageInfo {
        file,
        time: time.div_euclid(1000) * 1000,
        freq,
        format: format.into(),
    }
}

/// `20261221-141955`, en UTC.
pub(crate) fn stamp(time: i64) -> String {
    let secs = time.div_euclid(1000);
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    let (h, min, s) = (s / 3600, s / 60 % 60, s % 60);
    format!("{y:04}{m:02}{d:02}-{h:02}{min:02}{s:02}")
}

/// Al revés que [`stamp`]; `None` si no es una fecha que haya escrito `stamp`.
pub(crate) fn parse_stamp(when: &str) -> Option<i64> {
    if when.len() != 15 || !when.is_ascii() {
        return None;
    }
    let num = |r: std::ops::Range<usize>| when[r].parse::<i64>().ok();
    let days = days(num(0..4)?, num(4..6)?, num(6..8)?);
    let secs = ((days * 24 + num(9..11)?) * 60 + num(11..13)?) * 60 + num(13..15)?;
    (stamp(secs * 1000) == when).then_some(secs * 1000)
}

fn parse_name(file: &str) -> Option<ImageInfo> {
    let mut parts = file.strip_suffix(".png")?.split('_');
    let (when, freq, format) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let time = parse_stamp(when)?;
    let info = new_info(time, freq.parse().ok()?, &format.replace('-', " "));
    // Solo los nombres que escribe RustySDR: ida y vuelta tienen que coincidir.
    (info.file == file).then_some(info)
}

/// Fecha de un día contado desde 1970 (algoritmo de Howard Hinnant).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        yoe + era * 400 + (m <= 2) as i64,
        m,
        doy - (153 * mp + 2) / 5 + 1,
    )
}

fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = y - (m <= 2) as i64;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        let i = new_info(1_798_208_395_123, 14_230_000, "Martin M1");
        assert_eq!(i.file, "20261225-141955_14230000_Martin-M1.png");
        assert_eq!(parse_name(&i.file), Some(i));
        for bad in [
            "foto.png",
            "20261325-141955_14230000_X.png",
            "../20261225-141955_1_X.png",
            "20261225-141955_1_X.png.exe",
        ] {
            assert_eq!(parse_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn saves_lists_and_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("images");
        let store = ImageStore::open(path.clone());
        let a = new_info(1_000_000_000_000, 14_230_000, "Robot 36");
        let rgb = [10, 20, 30, 40, 50, 60];
        store.save(a.clone(), &rgb, 2, 1).unwrap();
        // Otro oyente, 3 s después: es la misma.
        let again = new_info(1_000_000_003_000, 14_230_100, "Robot 36");
        assert_eq!(store.save(again, &rgb, 2, 1).unwrap(), a);
        let b = new_info(1_000_000_100_000, 14_230_000, "Robot 36");
        store.save(b.clone(), &rgb, 2, 1).unwrap();
        std::fs::write(path.join("otra cosa.png"), "x").unwrap();
        let store = ImageStore::open(path);
        assert_eq!(store.list(), [b, a.clone()]);
        assert!(store.read(&a.file).unwrap().starts_with(b"\x89PNG"));
        assert!(store.read("otra cosa.png").is_none());
        assert!(store.read("../config.toml").is_none());
    }
}
