//! Escritura de los archivos: Opus dentro de Ogg (RFC 7845) o WAV.

use super::{Label, PART, Recording, Store, file_name, parse_name};
use crate::audio::{OpusStream, opus_bits};
use ogg::PacketWriter;
use ogg::writing::PacketWriteEndInfo;
use rsdr_core::config::{AudioQuality, RecordingFormat};
use std::fs::File;
use std::io::{BufWriter, Error, ErrorKind, Read, Result, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Lo que se adelanta el codificador, en muestras de 48 kHz: el reproductor lo saltea.
const PRE_SKIP: u64 = 312;
const WAV_HEADER: usize = 44;
/// Cada cuánto se cierra una página de Ogg: es lo más que se pierde si se corta la luz.
const PACKETS_PER_PAGE: u32 = 16;

enum Sink {
    Opus(Box<OggOpus>),
    Wav(BufWriter<File>),
}

struct OggOpus {
    encoder: OpusStream,
    out: PacketWriter<'static, BufWriter<File>>,
    serial: u32,
    /// La última trama espera, porque la del final va marcada.
    held: Option<Vec<u8>>,
    /// Muestras de 48 kHz ya escritas.
    position: u64,
    packets: u32,
}

/// Una grabación en curso. Al soltarla se cierra el archivo y entra en la lista.
pub struct Take {
    store: Arc<Store>,
    info: Recording,
    path: PathBuf,
    sink: Option<Sink>,
    rate: u32,
    samples: u64,
}

impl Take {
    pub fn start(store: &Arc<Store>, label: &Label, mut time: i64, rate: u32) -> Result<Self> {
        let format = store.config().format;
        std::fs::create_dir_all(&store.dir)?;
        // Otra tarea pudo empezar la misma grabación en el mismo segundo.
        let (name, path, file) = loop {
            let name = file_name(time, label, format);
            let path = store.dir.join(format!("{name}{PART}"));
            if !store.dir.join(&name).exists() {
                match File::create_new(&path) {
                    Ok(f) => break (name, path, f),
                    Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
                    Err(_) => {}
                }
            }
            time += 1000;
        };
        let info = parse_name(&name).ok_or(ErrorKind::InvalidFilename)?;
        let mut file = BufWriter::new(file);
        let sink = match format {
            RecordingFormat::Wav => {
                file.write_all(&wav_header(rate, 0))?;
                Sink::Wav(file)
            }
            RecordingFormat::Opus => Sink::Opus(Box::new(OggOpus::new(file, rate, &info)?)),
        };
        Ok(Self {
            store: store.clone(),
            info,
            path,
            sink: Some(sink),
            rate,
            samples: 0,
        })
    }

    pub fn push(&mut self, pcm: &[i16]) -> Result<()> {
        match &mut self.sink {
            Some(Sink::Opus(o)) => o.push(pcm)?,
            Some(Sink::Wav(f)) => {
                let bytes: Vec<u8> = pcm.iter().flat_map(|x| x.to_le_bytes()).collect();
                f.write_all(&bytes)?;
            }
            None => return Err(ErrorKind::BrokenPipe.into()),
        }
        self.samples += pcm.len() as u64;
        Ok(())
    }

    pub fn seconds(&self) -> f64 {
        self.samples as f64 / f64::from(self.rate)
    }

    pub fn finish(self) {}

    /// Era solo un ruido: no se guarda.
    pub fn discard(mut self) {
        self.sink = None;
        let _ = std::fs::remove_file(&self.path);
    }

    #[cfg(test)]
    pub fn abandon(mut self) {
        self.sink = None;
    }

    fn close(&mut self) -> Result<()> {
        let Some(sink) = self.sink.take() else {
            return Ok(());
        };
        match sink {
            Sink::Opus(o) => o.finish(self.samples * 48_000 / u64::from(self.rate))?,
            Sink::Wav(mut f) => {
                f.seek(SeekFrom::Start(0))?;
                f.write_all(&wav_header(self.rate, self.samples * 2))?;
                f.flush()?;
            }
        }
        let done = self.path.with_file_name(&self.info.file);
        std::fs::rename(&self.path, &done)?;
        self.info.bytes = std::fs::metadata(&done)?.len();
        self.info.seconds = self.seconds();
        self.store.add(self.info.clone());
        Ok(())
    }
}

impl Drop for Take {
    fn drop(&mut self) {
        if let Err(e) = self.close() {
            tracing::warn!("grabación {}: {e}", self.path.display());
        }
    }
}

impl OggOpus {
    fn new(file: BufWriter<File>, rate: u32, info: &Recording) -> Result<Self> {
        let encoder = OpusStream::new(rate, opus_bits(rate, AudioQuality::High))
            .ok_or(ErrorKind::Unsupported)?;
        let serial = info.time as u32;
        let mut out = PacketWriter::new(file);
        let mut head = b"OpusHead\x01\x01".to_vec();
        head.extend((PRE_SKIP as u16).to_le_bytes());
        head.extend(rate.to_le_bytes());
        head.extend([0, 0, 0]);
        out.write_packet(head, serial, PacketWriteEndInfo::EndPage, 0)?;
        let mut tags = b"OpusTags".to_vec();
        let mut text = |s: &str| {
            tags.extend((s.len() as u32).to_le_bytes());
            tags.extend(s.as_bytes());
        };
        text(crate::http::SOFTWARE);
        // Cuántos comentarios siguen.
        tags.extend(1u32.to_le_bytes());
        let title = format!(
            "TITLE={} {} MHz {}",
            info.name,
            info.freq as f64 / 1e6,
            info.mode.to_uppercase()
        );
        tags.extend((title.len() as u32).to_le_bytes());
        tags.extend(title.as_bytes());
        out.write_packet(tags, serial, PacketWriteEndInfo::EndPage, 0)?;
        Ok(Self {
            encoder,
            out,
            serial,
            held: None,
            position: 0,
            packets: 0,
        })
    }

    fn push(&mut self, pcm: &[i16]) -> Result<()> {
        for packet in self.encoder.push(pcm) {
            if let Some(ready) = self.held.replace(packet) {
                self.position += OpusStream::PACKET_48K;
                self.packets += 1;
                let end = if self.packets.is_multiple_of(PACKETS_PER_PAGE) {
                    PacketWriteEndInfo::EndPage
                } else {
                    PacketWriteEndInfo::NormalPacket
                };
                self.out
                    .write_packet(ready, self.serial, end, self.position)?;
            }
        }
        Ok(())
    }

    /// La posición de la última página dice dónde cortar: `total` son muestras de 48 kHz.
    fn finish(mut self, total: u64) -> Result<()> {
        // Con silencio al final sale también lo que el codificador tenía adentro.
        let pad = self.encoder.padding(PRE_SKIP);
        self.push(&vec![0; pad])?;
        let last = self.held.take().unwrap_or_default();
        self.out.write_packet(
            last,
            self.serial,
            PacketWriteEndInfo::EndStream,
            total + PRE_SKIP,
        )?;
        self.out.inner_mut().flush()
    }
}

fn wav_header(rate: u32, data: u64) -> [u8; WAV_HEADER] {
    let data = data.min(u64::from(u32::MAX) - 36) as u32;
    let mut h = [0; WAV_HEADER];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&1u16.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * 2).to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

/// Deja bien un archivo que quedó sin cerrar.
pub fn repair(path: &Path) -> Result<()> {
    let mut f = File::options().read(true).write(true).open(path)?;
    let mut head = [0; WAV_HEADER];
    f.read_exact(&mut head)?;
    if head.starts_with(b"RIFF") {
        let rate = u32::from_le_bytes(head[24..28].try_into().expect("4 bytes"));
        let data = f.metadata()?.len() - WAV_HEADER as u64;
        f.seek(SeekFrom::Start(0))?;
        return f.write_all(&wav_header(rate, data & !1));
    }
    // Hasta la última página entera.
    f.seek(SeekFrom::Start(0))?;
    let mut data = Vec::new();
    f.read_to_end(&mut data)?;
    let mut whole = 0;
    while let Some(page) = data.get(whole..).filter(|p| p.starts_with(PAGE)) {
        let Some(size) = page_size(page).filter(|n| *n <= page.len()) else {
            break;
        };
        whole += size;
    }
    f.set_len(whole as u64)
}

/// Cuánto dura.
pub fn seconds(path: &Path) -> Result<f64> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut head = [0; WAV_HEADER];
    f.read_exact(&mut head)?;
    if head.starts_with(b"RIFF") {
        let rate = u32::from_le_bytes(head[24..28].try_into().expect("4 bytes"));
        return Ok((len - WAV_HEADER as u64) as f64 / 2.0 / f64::from(rate.max(1)));
    }
    // La posición de la última página, que mide 64 kB como mucho.
    f.seek(SeekFrom::Start(len.saturating_sub(66_000)))?;
    let mut tail = Vec::new();
    f.read_to_end(&mut tail)?;
    let end = (0..tail.len())
        .rev()
        .filter(|i| tail[*i..].starts_with(PAGE))
        .find_map(|i| {
            Some(u64::from_le_bytes(
                tail.get(i + 6..i + 14)?.try_into().ok()?,
            ))
        })
        .ok_or_else(|| Error::from(ErrorKind::InvalidData))?;
    Ok(end.saturating_sub(PRE_SKIP) as f64 / 48_000.0)
}

/// Cómo empieza cada página de Ogg.
const PAGE: &[u8] = b"OggS";

fn page_size(page: &[u8]) -> Option<usize> {
    let segments = usize::from(*page.get(26)?);
    let table = page.get(27..27 + segments)?;
    Some(27 + segments + table.iter().map(|n| usize::from(*n)).sum::<usize>())
}
