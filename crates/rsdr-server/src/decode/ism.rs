//! Sensores de 433, 868 y 915 MHz (termómetros, estaciones meteorológicas, medidores, neumáticos,
//! controles remotos…), con el programa `rtl_433`, que conoce más de 200 aparatos.
//!
//! Se le pasa por la entrada la parte de la banda que rodea a la frecuencia sintonizada, y devuelve
//! una línea de JSON por mensaje.

use super::DigitalMode;
use super::iq::{IqMode, Tuning};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::Text;
use rsdr_core::protocol::Decoded;
use rsdr_dsp::channel::Channel;
use serde_json::{Map, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;

/// Banda que se escucha: la de siempre en 433 MHz, y más ancha en 868 y 915, donde los aparatos
/// transmiten más rápido y más separados.
const WIDTH: f64 = 250_000.0;
const WIDE: f64 = 1_000_000.0;
/// Los sensores repiten cada mensaje varias veces seguidas: se muestra uno (ms).
const REPEATED: i64 = 2_000;

pub struct Ism {
    channel: Channel,
    freq: u64,
    child: Child,
    /// `None` cuando el programa se cerró.
    input: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    recent: Vec<(i64, Map<String, Value>)>,
    scratch: Vec<Complex32>,
    bytes: Vec<u8>,
}

/// Qué banda darle: tasa mínima y desplazamiento, sin salirse de lo que se recibe.
fn window(t: Tuning) -> Option<(f64, f64)> {
    let rate = t.rate as f64;
    if rate < 0.8 * WIDTH {
        return None;
    }
    let width = if t.center > 800_000_000 { WIDE } else { WIDTH };
    let width = width.min(rate);
    let room = (rate - width) / 2.0;
    Some((width, t.offset.clamp(-room, room)))
}

impl Ism {
    pub fn new(t: Tuning, program: &Path) -> Result<Self, Text> {
        Self::with(t, Command::new(program))
    }

    fn with(t: Tuning, mut command: Command) -> Result<Self, Text> {
        let (width, offset) = window(t).ok_or_else(|| {
            rsdr_core::text!(
                "Este perfil recibe una banda demasiado angosta para los sensores (hacen falta 250 kHz).",
                "This profile receives too narrow a band for the sensors (250 kHz are needed)."
            )
        })?;
        let channel = Channel::whole(t.rate as f64, offset, width);
        let freq = t.center.saturating_add_signed(offset.round() as i64);
        command
            .args(["-r", "cs16:-", "-F", "json", "-M", "level", "-C", "si"])
            .args(["-s", &(channel.rate().round() as u64).to_string()])
            .args(["-f", &freq.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Sin ventana de consola en la app de escritorio.
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().map_err(|e| {
            rsdr_core::text!(
                "No se pudo abrir rtl_433: {e}",
                "Could not open rtl_433: {e}"
            )
        })?;
        let input = child.stdin.take();
        let output = child.stdout.take();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            // Termina solo cuando el programa se cierra.
            for line in output.into_iter().flat_map(|o| BufReader::new(o).lines()) {
                let Ok(line) = line else { return };
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        Ok(Self {
            channel,
            freq,
            child,
            input,
            lines,
            recent: Vec::new(),
            scratch: Vec::new(),
            bytes: Vec::new(),
        })
    }

    fn message(&mut self, line: &str, now: i64) -> Option<Decoded> {
        let (d, key) = parse(line, self.freq, now)?;
        self.recent.retain(|(t, _)| now - t < REPEATED);
        if self.recent.iter().any(|(_, k)| *k == key) {
            return None;
        }
        self.recent.push((now, key));
        Some(d)
    }
}

impl IqMode for Ism {
    fn process(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<DspOutput>) {
        self.scratch.clear();
        self.channel.process(iq, &mut self.scratch);
        self.bytes.clear();
        for z in &self.scratch {
            for v in [z.re, z.im] {
                self.bytes.extend(((v * 32_767.0) as i16).to_le_bytes());
            }
        }
        if let Some(input) = &mut self.input
            && input.write_all(&self.bytes).is_err()
        {
            self.input = None;
            out.push(DspOutput::VoiceProblem(Some(rsdr_core::text!(
                "rtl_433 se cerró solo. Probá con una versión más nueva.",
                "rtl_433 closed by itself. Try a newer version."
            ))));
        }
        while let Ok(line) = self.lines.try_recv() {
            if let Some(d) = self.message(&line, now) {
                out.push(DspOutput::Decoded(Box::new(d)));
            }
        }
    }
}

impl Drop for Ism {
    fn drop(&mut self) {
        self.input = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Un mensaje de `rtl_433`, y lo que lo distingue de otro (sin el nivel ni la hora).
fn parse(line: &str, freq: u64, now: i64) -> Option<(Decoded, Map<String, Value>)> {
    let Value::Object(mut data) = serde_json::from_str(line).ok()? else {
        return None;
    };
    let model = data.get("model")?.as_str()?.to_string();
    let db = data.get("snr").and_then(Value::as_f64);
    // La frecuencia medida viene en MHz.
    let measured = ["freq", "freq1"]
        .iter()
        .find_map(|k| data.get(*k)?.as_f64())
        .map(|mhz| (mhz * 1e6).round() as u64)
        .filter(|f| f.abs_diff(freq) < 2_000_000);
    for k in [
        "time", "mod", "freq", "freq1", "freq2", "rssi", "snr", "noise", "mic",
    ] {
        data.remove(k);
    }
    let text = |k: &str| match data.get(k)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let name = [Some(model), text("id"), text("channel")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    let d = Decoded {
        mode: DigitalMode::Ism.name().into(),
        time: now,
        db: db.map(|v| (v * 10.0).round() as f32 / 10.0),
        freq: measured.unwrap_or(freq),
        callsign: Some(name),
        ism: Some(Value::Object(data.clone())),
        ..Default::default()
    };
    Some((d, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"time" : "@0.123s", "model" : "Acurite-Tower", "id" : 11524, "channel" : "A", "battery_ok" : 1, "temperature_C" : 21.4, "humidity" : 48, "mic" : "CHECKSUM", "mod" : "ASK", "freq" : 433.938, "rssi" : -0.123, "snr" : 24.873, "noise" : -24.996}"#;

    fn tuning(center: u64, rate: u64, offset: f64) -> Tuning {
        Tuning {
            center,
            rate,
            offset,
        }
    }

    #[test]
    fn messages() {
        let (d, _) = parse(LINE, 433_920_000, 9).unwrap();
        assert_eq!(d.callsign.as_deref(), Some("Acurite-Tower 11524 A"));
        assert_eq!((d.freq, d.db), (433_938_000, Some(24.9)));
        let i = d.ism.unwrap();
        assert_eq!(
            (&i["temperature_C"], &i["humidity"]),
            (&21.4.into(), &48.into())
        );
        assert!(i.get("rssi").is_none() && i.get("time").is_none());
        for bad in ["", "rtl_433 version 25.12", "{}", "[1]"] {
            assert!(parse(bad, 0, 0).is_none());
        }
    }

    #[test]
    fn stays_inside_the_band() {
        let w = |c, r, o| window(tuning(c, r, o));
        assert_eq!(
            w(433_920_000, 1_024_000, 100_000.0),
            Some((WIDTH, 100_000.0))
        );
        assert_eq!(
            w(433_920_000, 1_024_000, 500_000.0),
            Some((WIDTH, 387_000.0))
        );
        assert_eq!(w(868_500_000, 2_400_000, 0.0), Some((WIDE, 0.0)));
        assert_eq!(w(433_920_000, 240_000, 9_000.0), Some((240_000.0, 0.0)));
        assert_eq!(w(433_920_000, 48_000, 0.0), None);
    }

    /// Hace de `rtl_433` para la prueba siguiente: mira lo que le llega y contesta.
    #[test]
    #[ignore = "la usa la otra prueba"]
    fn pretend_program() {
        if std::env::var_os("RSDR_PRETEND").is_none() {
            return;
        }
        let mut b = vec![0; 100_000];
        std::io::Read::read_exact(&mut std::io::stdin(), &mut b).unwrap();
        // El tono sintonizado queda quieto en el centro.
        let quiet = b[50_000..]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|c| i16::from_le_bytes([c[0], c[1]]).abs_diff(16_383) < 600);
        println!();
        if quiet {
            println!("{LINE}\n{LINE}");
        }
    }

    #[test]
    fn talks_to_the_program() {
        let mut c = Command::new(std::env::current_exe().unwrap());
        // Después de `--skip` va un texto cualquiera: las opciones de rtl_433 quedan como filtros.
        c.env("RSDR_PRETEND", "1").args([
            "decode::ism::tests::pretend_program",
            "--exact",
            "--ignored",
            "--nocapture",
            "--",
        ]);
        let mut ism = match Ism::with(tuning(433_900_000, 1_000_000, 20_000.0), c) {
            Ok(i) => i,
            Err(e) => panic!("{}", e.es),
        };
        let mut iq = vec![Complex32::new(0.5, 0.0); 20_000];
        rsdr_dsp::nco::Shifter::new(1e6, 20_000.0).process_in_place(&mut iq);
        let mut out = Vec::new();
        for i in 0..200 {
            ism.process(&iq, i, &mut out);
            if out.iter().any(|o| matches!(o, DspOutput::Decoded(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // Llegó dos veces y se muestra una.
        let got: Vec<u64> = out
            .iter()
            .filter_map(|o| match o {
                DspOutput::Decoded(d) => Some(d.freq),
                _ => None,
            })
            .collect();
        assert_eq!(got, [433_938_000]);
    }

    /// `RTL_433`: el programa; `ISM_FILE`: grabación IQ de 8 bits a 250 kS/s en 433,92 MHz.
    #[test]
    #[ignore = "necesita rtl_433 y una grabación"]
    fn real_recording() {
        let program = std::env::var("RTL_433").unwrap();
        let raw = std::fs::read(std::env::var("ISM_FILE").unwrap()).unwrap();
        let mut iq: Vec<Complex32> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| Complex32::new(f32::from(c[0]) - 127.5, f32::from(c[1]) - 127.5) / 127.5)
            .collect();
        iq.resize(iq.len() + 500_000, Complex32::default());
        let mut ism = Ism::new(tuning(433_920_000, 250_000, 0.0), Path::new(&program))
            .ok()
            .unwrap();
        let mut out = Vec::new();
        for c in iq.chunks(12_500) {
            ism.process(c, 0, &mut out);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
        ism.process(&[], 0, &mut out);
        for o in &out {
            if let DspOutput::Decoded(d) = o {
                println!("{:?} {:?} {}", d.callsign, d.db, d.ism.as_ref().unwrap());
            }
        }
        assert!(!out.is_empty());
    }
}
