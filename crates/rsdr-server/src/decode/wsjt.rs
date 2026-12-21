//! FT8, FT4 y WSPR con los programas de WSJT-X (`jt9` y `wsprd`), como hace OpenWebRX.
//!
//! El audio USB (12 kHz) se corta por ciclos UTC; al terminar cada ciclo se escribe un WAV
//! en una carpeta temporal y se corre el decodificador sobre él.

use super::DigitalMode;
use rsdr_core::protocol::Decoded;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Semaphore;

/// Tasa de audio que esperan `jt9` y `wsprd`.
pub const RATE: u32 = 12_000;

/// Ciclos que se decodifican a la vez (cada `jt9` usa un núcleo durante 1-3 s).
static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| {
    let n = std::thread::available_parallelism().map_or(2, |n| n.get());
    Semaphore::new(n.div_ceil(2).max(1))
});

/// Dónde están los programas de WSJT-X.
#[derive(Clone, Debug)]
pub struct Tools {
    pub jt9: Option<PathBuf>,
    pub wsprd: Option<PathBuf>,
    pub depth: u8,
}

impl Tools {
    /// Busca en la carpeta configurada, en el PATH y en las carpetas de instalación habituales.
    pub fn find(configured: Option<&str>, depth: u8) -> Self {
        let dirs = search_dirs(configured);
        Self {
            jt9: find_in(&dirs, "jt9"),
            wsprd: find_in(&dirs, "wsprd"),
            depth,
        }
    }

    pub fn program(&self, mode: DigitalMode) -> Option<&Path> {
        match mode {
            DigitalMode::Wspr => self.wsprd.as_deref(),
            DigitalMode::Ft8 | DigitalMode::Ft4 => self.jt9.as_deref(),
            _ => None,
        }
    }

    /// Por qué no se puede decodificar `mode`, para mostrarlo en la interfaz.
    pub fn problem(&self, mode: DigitalMode) -> Option<rsdr_core::Text> {
        (mode.is_wsjt() && self.program(mode).is_none()).then(|| {
            let prog = if mode == DigitalMode::Wspr {
                "wsprd"
            } else {
                "jt9"
            };
            let label = mode.label();
            rsdr_core::text!(
                "Para decodificar {label} hace falta WSJT-X (el programa {prog}). Instalalo desde \
                 https://wsjt.sourceforge.io o indicá su carpeta en Configuración → General.",
                "Decoding {label} needs WSJT-X (the {prog} program). Install it from \
                 https://wsjt.sourceforge.io or set its folder in Settings → General."
            )
        })
    }
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn search_dirs(configured: Option<&str>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(c) = configured.filter(|c| !c.trim().is_empty()) {
        let c = PathBuf::from(c.trim());
        dirs.push(c.join("bin"));
        dirs.push(c);
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    if cfg!(windows) {
        dirs.push(PathBuf::from(r"C:\WSJT\wsjtx\bin"));
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(p) = std::env::var_os(var) {
                dirs.push(PathBuf::from(&p).join("wsjtx").join("bin"));
            }
        }
    } else if cfg!(target_os = "macos") {
        dirs.push(PathBuf::from("/Applications/wsjtx.app/Contents/MacOS"));
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    } else {
        dirs.push(PathBuf::from("/usr/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    dirs
}

fn find_in(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    let file = exe(name);
    dirs.iter().map(|d| d.join(&file)).find(|p| p.is_file())
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Junta el audio de un ciclo UTC. Cuando empieza el siguiente ciclo, devuelve el anterior
/// si se grabó lo suficiente (al menos el 80 %).
pub struct Chopper {
    mode: DigitalMode,
    slot: i64,
    samples: Vec<i16>,
}

pub struct Cycle {
    pub mode: DigitalMode,
    /// Inicio del ciclo (ms desde 1970, UTC).
    pub start_ms: i64,
    pub samples: Vec<i16>,
}

impl Chopper {
    pub fn new(mode: DigitalMode) -> Self {
        Self {
            mode,
            slot: -1,
            samples: Vec::new(),
        }
    }

    fn cycle_len(&self) -> usize {
        (self.mode.interval_ms() * RATE as u64 / 1000) as usize
    }

    /// Agrega audio recibido en `now_ms` (el final del bloque).
    pub fn push(&mut self, pcm: &[i16], now_ms: i64) -> Option<Cycle> {
        let interval = self.mode.interval_ms() as i64;
        let slot = now_ms.div_euclid(interval);
        let mut done = None;
        if slot != self.slot {
            if self.slot >= 0 && self.samples.len() * 5 >= self.cycle_len() * 4 {
                let mut samples = std::mem::take(&mut self.samples);
                let len = self.cycle_len();
                // Si faltó el principio, se rellena con silencio para que el tiempo cuadre.
                if samples.len() < len {
                    let mut padded = vec![0; len - samples.len()];
                    padded.extend_from_slice(&samples);
                    samples = padded;
                }
                samples.truncate(len);
                done = Some(Cycle {
                    mode: self.mode,
                    start_ms: self.slot * interval,
                    samples,
                });
            }
            self.samples.clear();
            self.slot = slot;
            // La parte del bloque que cae en el ciclo nuevo.
            let into = ((now_ms - slot * interval) as usize * RATE as usize / 1000).min(pcm.len());
            self.samples.extend_from_slice(&pcm[pcm.len() - into..]);
            return done;
        }
        self.samples.extend_from_slice(pcm);
        done
    }
}

/// WAV PCM de 16 bits, mono, 12 kHz.
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&s.to_le_bytes());
    }
    b
}

/// `yymmdd_hhmmss`, el nombre de archivo que usa WSJT-X.
fn file_stamp(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Fecha civil a partir de días desde 1970 (algoritmo de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{:02}{m:02}{d:02}_{:02}{:02}{:02}",
        y % 100,
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Decodifica un ciclo. `dial_hz` es la frecuencia de la portadora USB.
pub async fn decode(tools: &Tools, cycle: Cycle, dial_hz: u64) -> anyhow::Result<Vec<Decoded>> {
    let Some(program) = tools.program(cycle.mode).filter(|_| cycle.mode.is_wsjt()) else {
        anyhow::bail!("falta el decodificador");
    };
    let _slot = SLOTS.acquire().await?;
    let dir = tempdir()?;
    let name = format!("{}.wav", file_stamp(cycle.start_ms));
    tokio::fs::write(dir.path().join(&name), wav_bytes(&cycle.samples)).await?;

    let mut cmd = tokio::process::Command::new(program);
    cmd.current_dir(dir.path()).kill_on_drop(true);
    match cycle.mode {
        DigitalMode::Ft8 => cmd.args(["--ft8", "-d", &tools.depth.to_string()]),
        DigitalMode::Ft4 => cmd.args(["--ft4", "-d", &tools.depth.to_string()]),
        DigitalMode::Wspr => {
            if tools.depth >= 3 {
                cmd.arg("-d");
            }
            cmd.args(["-f", &format!("{:.6}", dial_hz as f64 / 1e6)])
        }
        _ => unreachable!("solo FT8, FT4 y WSPR usan WSJT-X"),
    };
    cmd.arg(&name);
    #[cfg(windows)]
    {
        // Sin ventana de consola en la app de escritorio.
        cmd.creation_flags(0x0800_0000);
    }
    let out = tokio::time::timeout(
        std::time::Duration::from_millis(cycle.mode.interval_ms().max(30_000)),
        cmd.output(),
    )
    .await??;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text
        .lines()
        .filter_map(|l| parse_line(cycle.mode, l, cycle.start_ms, dial_hz))
        .collect())
}

/// Carpeta temporal que se borra al soltarla.
struct TempDir(PathBuf);

impl TempDir {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tempdir() -> std::io::Result<TempDir> {
    let mut rnd = [0u8; 8];
    let _ = getrandom::fill(&mut rnd);
    let p = std::env::temp_dir().join(format!("rustysdr-{}", hex::encode(rnd)));
    std::fs::create_dir_all(&p)?;
    Ok(TempDir(p))
}

/// Interpreta una línea de `jt9` o `wsprd`.
pub fn parse_line(mode: DigitalMode, line: &str, start_ms: i64, dial_hz: u64) -> Option<Decoded> {
    if line.starts_with('<') || line.trim().is_empty() {
        return None;
    }
    let mut it = line.split_whitespace();
    let _time = it.next()?;
    let db: f32 = it.next()?.parse().ok()?;
    let dt: f32 = it.next()?.parse().ok()?;
    let (freq, msg) = if mode == DigitalMode::Wspr {
        let mhz: f64 = it.next()?.parse().ok()?;
        let _drift = it.next()?;
        ((mhz * 1e6).round() as u64, it.collect::<Vec<_>>().join(" "))
    } else {
        let audio: u64 = it.next()?.parse().ok()?;
        let rest: Vec<&str> = it.collect();
        // El marcador de modo (`~` FT8, `+` FT4) va antes del mensaje.
        let rest = match rest.first() {
            Some(&("~" | "+" | "#" | "@" | ":" | "&" | "$")) => &rest[1..],
            _ => &rest[..],
        };
        // jt9 agrega a veces "a1", "a2"… (decodificación con información previa) al final.
        let mut rest = rest.to_vec();
        if rest.len() > 1 && rest.last().is_some_and(|t| is_ap_marker(t)) {
            rest.pop();
        }
        (dial_hz + audio, rest.join(" "))
    };
    if msg.is_empty() {
        return None;
    }
    let mut d = Decoded {
        mode: mode.name().into(),
        time: start_ms,
        db: Some(db),
        dt: Some(dt),
        freq,
        msg: msg.clone(),
        ..Default::default()
    };
    if mode == DigitalMode::Wspr {
        parse_wspr(&mut d);
    } else {
        parse_qso(&mut d);
    }
    Some(d)
}

fn is_ap_marker(t: &str) -> bool {
    t.len() == 2 && t.starts_with('a') && t.as_bytes()[1].is_ascii_digit() || t == "?"
}

fn is_locator(t: &str) -> bool {
    let b = t.as_bytes();
    t != "RR73"
        && matches!(b.len(), 4 | 6)
        && (b'A'..=b'R').contains(&b[0])
        && (b'A'..=b'R').contains(&b[1])
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
        && (b.len() == 4 || b[4..].iter().all(|c| c.is_ascii_alphabetic()))
}

/// Limpia un indicativo (`<LU1ABC>` → `LU1ABC`) y comprueba que lo parezca.
fn callsign(t: &str) -> Option<String> {
    let c = t.trim_start_matches('<').trim_end_matches('>');
    let ok = c.len() >= 3
        && c.len() <= 12
        && c.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/')
        && c.bytes().any(|b| b.is_ascii_digit())
        && c.bytes().any(|b| b.is_ascii_uppercase())
        && c != "...";
    ok.then(|| c.to_string())
}

/// FT8/FT4: `CQ LU1ABC GF05`, `W1AW LU1ABC GF05`, `W1AW LU1ABC R-12`, `W1AW LU1ABC RR73`…
fn parse_qso(d: &mut Decoded) {
    let t: Vec<&str> = d.msg.split_whitespace().collect();
    if t.len() < 2 {
        return;
    }
    let cq = t[0] == "CQ";
    if let Some(last) = t.last()
        && is_locator(last)
        && t.len() >= 3
    {
        let mut i = t.len() - 2;
        if t[i] == "R" && i > 0 {
            i -= 1;
        }
        d.callsign = callsign(t[i]);
        d.locator = d.callsign.as_ref().map(|_| last.to_string());
    } else if t.len() >= 3 || !cq {
        // Sin locator: el segundo indicativo es quien transmite.
        let i = if cq { t.len() - 1 } else { 1 };
        d.callsign = t.get(i).and_then(|c| callsign(c));
    }
    if !cq && t.len() >= 2 {
        d.callee = callsign(t[0]);
    }
}

/// WSPR: `LU1ABC GF05 37` (indicativo, locator y potencia en dBm).
fn parse_wspr(d: &mut Decoded) {
    let t: Vec<&str> = d.msg.split_whitespace().collect();
    if let [call, loc, ..] = t[..] {
        if is_locator(loc) {
            d.callsign = callsign(call);
            d.locator = Some(loc.to_string());
        } else {
            d.callsign = callsign(call);
        }
    } else if let [call] = t[..] {
        d.callsign = callsign(call);
    }
}

/// FT8, FT4 o WSPR: graba cada ciclo y lo manda a decodificar cuando termina.
pub struct WsjtDecoder {
    chopper: Chopper,
    tools: Arc<Tools>,
    tx: tokio::sync::mpsc::Sender<crate::dsp::DspOutput>,
}

impl WsjtDecoder {
    pub fn new(mode: DigitalMode, ctx: &super::Context) -> Self {
        Self {
            chopper: Chopper::new(mode),
            tools: ctx.tools.clone(),
            tx: ctx.tx.clone(),
        }
    }
}

impl super::Decoder for WsjtDecoder {
    fn audio(&mut self, pcm: &[i16], dial: u64) {
        if let Some(cycle) = self.chopper.push(pcm, now_ms()) {
            spawn_decode(self.tools.clone(), cycle, dial, self.tx.clone());
        }
    }

    fn retune(&mut self) {
        self.chopper = Chopper::new(self.chopper.mode);
    }
}

/// Decodifica en segundo plano y entrega los resultados por `out`.
pub fn spawn_decode(
    tools: Arc<Tools>,
    cycle: Cycle,
    dial_hz: u64,
    out: tokio::sync::mpsc::Sender<crate::dsp::DspOutput>,
) {
    tokio::spawn(async move {
        let mode = cycle.mode;
        match decode(&tools, cycle, dial_hz).await {
            Ok(list) => {
                for d in list {
                    if out
                        .send(crate::dsp::DspOutput::Decoded(Box::new(d)))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            Err(e) => tracing::warn!("{}: no se pudo decodificar: {e:#}", mode.label()),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_jt9_ft8() {
        let d = parse_line(
            DigitalMode::Ft8,
            "000001 -12  0.0 1500 ~  CQ LU1ABC GF05",
            1000,
            14_074_000,
        )
        .unwrap();
        assert_eq!(d.freq, 14_075_500);
        assert_eq!(d.db, Some(-12.0));
        assert_eq!(d.msg, "CQ LU1ABC GF05");
        assert_eq!(d.callsign.as_deref(), Some("LU1ABC"));
        assert_eq!(d.locator.as_deref(), Some("GF05"));
        assert_eq!(d.callee, None);
    }

    #[test]
    fn parses_qso_messages() {
        let p = |m: &str| {
            parse_line(
                DigitalMode::Ft4,
                &format!("120000  -5  0.1  800 +  {m}"),
                0,
                0,
            )
            .unwrap()
        };
        let d = p("W1AW LU1ABC R GF05");
        assert_eq!(
            (
                d.callsign.as_deref(),
                d.locator.as_deref(),
                d.callee.as_deref()
            ),
            (Some("LU1ABC"), Some("GF05"), Some("W1AW"))
        );
        let d = p("W1AW LU1ABC RR73");
        assert_eq!(
            (d.callsign.as_deref(), d.locator.as_deref()),
            (Some("LU1ABC"), None)
        );
        let d = p("CQ DX <PY2XYZ> GG66");
        assert_eq!(d.callsign.as_deref(), Some("PY2XYZ"));
        let d = p("W1AW LU1ABC -12 a2");
        assert_eq!(d.msg, "W1AW LU1ABC -12");
        assert!(parse_line(DigitalMode::Ft8, "<DecodeFinished>   0   1        0", 0, 0).is_none());
    }

    #[test]
    fn parses_wsprd() {
        let d = parse_line(
            DigitalMode::Wspr,
            "1200   7  0.0  10.140196  0  LU1ABC GF05 37 ",
            0,
            10_138_700,
        )
        .unwrap();
        assert_eq!(d.freq, 10_140_196);
        assert_eq!(
            (d.callsign.as_deref(), d.locator.as_deref()),
            (Some("LU1ABC"), Some("GF05"))
        );
    }

    #[test]
    fn chopper_cuts_on_cycle_boundaries() {
        let mut c = Chopper::new(DigitalMode::Ft8);
        let frame = vec![1i16; 240]; // 20 ms
        let mut t = 15_000 * 10 + 20;
        let mut cycles = Vec::new();
        for _ in 0..(750 * 2 + 10) {
            if let Some(cy) = c.push(&frame, t) {
                cycles.push(cy);
            }
            t += 20;
        }
        assert_eq!(cycles.len(), 2);
        assert_eq!(cycles[1].start_ms, 165_000);
        assert_eq!(cycles[0].start_ms, 150_000);
        assert_eq!(cycles[0].samples.len(), 180_000);
    }

    #[test]
    fn stamp_is_utc() {
        assert_eq!(file_stamp(1_798_200_015_000), "261225_120015");
    }

    /// Con WSJT-X instalado: genera una señal FT8 con `ft8sim` y la decodifica de punta a punta.
    #[tokio::test]
    async fn decodes_ft8sim_with_jt9() {
        let tools = Tools::find(None, 3);
        let dirs = search_dirs(None);
        let (Some(_), Some(sim)) = (&tools.jt9, find_in(&dirs, "ft8sim")) else {
            eprintln!("WSJT-X no está instalado: se saltea");
            return;
        };
        let dir = tempdir().unwrap();
        let st = std::process::Command::new(sim)
            .current_dir(dir.path())
            .args(["CQ LU1ABC GF05", "1200", "0", "0", "0", "1", "-10"])
            .output()
            .unwrap();
        assert!(st.status.success());
        let wav = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .find(|e| e.path().extension().is_some_and(|x| x == "wav"))
            .unwrap();
        let bytes = std::fs::read(wav.path()).unwrap();
        let samples: Vec<i16> = bytes[44..]
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        let cycle = Cycle {
            mode: DigitalMode::Ft8,
            start_ms: 1_798_200_015_000,
            samples,
        };
        let list = decode(&tools, cycle, 14_074_000).await.unwrap();
        let d = list
            .iter()
            .find(|d| d.msg == "CQ LU1ABC GF05")
            .expect("decodificado");
        assert_eq!(d.freq, 14_075_200);
        assert_eq!(d.locator.as_deref(), Some("GF05"));
    }
}
