//! Sintonía a la par con un equipo de radio, a través de `rigctld` (Hamlib).
//!
//! Lee y cambia la frecuencia y el modo; nunca transmite. Solo para quien inició sesión: un
//! visitante no puede mover el equipo.

use crate::AppState;
use crate::admin::{Admin, ApiError, bad, with_lang};
use crate::decode::ListenMode;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use rsdr_core::text;
use rsdr_dsp::Mode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{Error, ErrorKind};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const TIMEOUT: Duration = Duration::from_secs(3);

/// La conexión abierta, y con qué servidor.
#[derive(Default)]
pub struct Rig {
    link: tokio::sync::Mutex<Option<(String, BufReader<TcpStream>)>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Tuning {
    freq_hz: u64,
    /// Modo de RustySDR; `None` si el equipo está en uno que no tenemos.
    mode: Option<&'static str>,
}

impl Rig {
    /// Manda un comando y devuelve las líneas de la respuesta.
    async fn command(&self, server: &str, command: &str) -> std::io::Result<Vec<String>> {
        let mut link = self.link.lock().await;
        if link.as_ref().is_some_and(|(s, _)| s != server) {
            *link = None;
        }
        // Si la conexión guardada se cortó, se prueba una vez más con una nueva.
        loop {
            let reused = link.is_some();
            if link.is_none() {
                let stream = crate::http::connect(server).await?;
                *link = Some((server.to_string(), BufReader::new(stream)));
            }
            let (_, stream) = link.as_mut().expect("recién conectado");
            let result = tokio::time::timeout(TIMEOUT, exchange(stream, command))
                .await
                .unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()));
            match result {
                Ok((lines, 0)) => return Ok(lines),
                Ok((_, code)) => return Err(Error::other(format!("Hamlib RPRT {code}"))),
                Err(e) => {
                    *link = None;
                    if !reused || e.kind() == ErrorKind::TimedOut {
                        return Err(e);
                    }
                }
            }
        }
    }

    async fn read(&self, server: &str) -> std::io::Result<Tuning> {
        let value = |lines: &[String], name: &str| -> Option<String> {
            lines
                .iter()
                .find_map(|l| Some(l.strip_prefix(name)?.trim().to_string()))
        };
        let lines = self.command(server, "+\\get_freq").await?;
        let freq: f64 = value(&lines, "Frequency:")
            .and_then(|v| v.parse().ok())
            .ok_or(ErrorKind::InvalidData)?;
        let lines = self.command(server, "+\\get_mode").await?;
        let mode = value(&lines, "Mode:").and_then(|m| from_hamlib(&m));
        Ok(Tuning {
            freq_hz: freq.round() as u64,
            mode: mode.map(|m| m.name()),
        })
    }

    async fn write(&self, server: &str, freq: u64, mode: Mode) -> std::io::Result<()> {
        // Primero el modo: en algunos equipos cambiarlo corre la frecuencia.
        let hamlib = to_hamlib(mode);
        let lines = self.command(server, "+\\get_mode").await?;
        let same = lines
            .iter()
            .filter_map(|l| from_hamlib(l.strip_prefix("Mode:")?.trim()))
            .any(|m| to_hamlib(m) == hamlib);
        if !same {
            self.command(server, &format!("+\\set_mode {hamlib} 0"))
                .await?;
        }
        self.command(server, &format!("+\\set_freq {freq}")).await?;
        Ok(())
    }
}

/// Las respuestas extendidas terminan con `RPRT` y un código (0 = bien).
async fn exchange(
    s: &mut BufReader<TcpStream>,
    command: &str,
) -> std::io::Result<(Vec<String>, i32)> {
    s.get_mut()
        .write_all(format!("{command}\n").as_bytes())
        .await?;
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        if s.read_line(&mut line).await? == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        let line = line.trim();
        if let Some(code) = line.strip_prefix("RPRT") {
            let code = code.trim().parse().map_err(|_| ErrorKind::InvalidData)?;
            return Ok((lines, code));
        }
        lines.push(line.to_string());
        if lines.len() > 50 {
            return Err(ErrorKind::InvalidData.into());
        }
    }
}

fn from_hamlib(mode: &str) -> Option<Mode> {
    Some(match mode {
        "USB" | "PKTUSB" | "RTTY" => Mode::Usb,
        "LSB" | "PKTLSB" | "RTTYR" => Mode::Lsb,
        "CW" | "CWR" => Mode::Cw,
        "AM" | "PKTAM" => Mode::Am,
        "AMS" | "SAM" => Mode::Sam,
        "FM" | "PKTFM" | "FMN" => Mode::Nfm,
        "WFM" => Mode::Wfm,
        _ => return None,
    })
}

fn to_hamlib(mode: Mode) -> &'static str {
    match mode {
        Mode::Usb => "USB",
        Mode::Lsb => "LSB",
        Mode::Cw => "CW",
        // Pocos equipos tienen AM sincrónica.
        Mode::Am | Mode::Sam => "AM",
        Mode::Nfm => "FM",
        Mode::Wfm => "WFM",
    }
}

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v2/rig", get(state).put(tune))
        .layer(axum::middleware::from_fn(with_lang))
}

fn unreachable(server: &str, e: Error) -> ApiError {
    ApiError(
        StatusCode::BAD_GATEWAY,
        text!(
            "el equipo de radio no contesta ({server}): {e}",
            "the radio does not answer ({server}): {e}"
        ),
    )
}

/// Dónde está sintonizado el equipo; `enabled: false` si no hay uno configurado.
async fn state(_: Admin, State(app): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let rig = app.live().config.rig.clone();
    if !rig.enabled {
        return Ok(Json(json!({ "enabled": false })));
    }
    let t = app
        .rig
        .read(&rig.server)
        .await
        .map_err(|e| unreachable(&rig.server, e))?;
    Ok(Json(
        json!({ "enabled": true, "freq_hz": t.freq_hz, "mode": t.mode }),
    ))
}

#[derive(Deserialize)]
struct Tune {
    freq_hz: u64,
    mode: String,
}

async fn tune(
    _: Admin,
    State(app): State<Arc<AppState>>,
    Json(t): Json<Tune>,
) -> Result<Json<Value>, ApiError> {
    let rig = app.live().config.rig.clone();
    let mode: ListenMode = t.mode.parse().map_err(|_| {
        let mode = &t.mode;
        bad(text!("modo desconocido: {mode}", "unknown mode: {mode}"))
    })?;
    if !rig.enabled {
        return Err(bad(text!(
            "no hay un equipo de radio configurado",
            "no radio is set up"
        )));
    }
    app.rig
        .write(&rig.server, t.freq_hz, mode.demod)
        .await
        .map_err(|e| unreachable(&rig.server, e))?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    /// Un `rigctld` de mentira. Después de `cut` comandos corta la conexión una vez.
    async fn radio(cut: usize) -> (String, Arc<std::sync::Mutex<(u64, String)>>) {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap().to_string();
        let state = Arc::new(std::sync::Mutex::new((14_074_000, "USB".to_string())));
        let shared = state.clone();
        tokio::spawn(async move {
            let mut left = cut;
            while let Ok((mut s, _)) = server.accept().await {
                loop {
                    let mut buf = [0; 200];
                    let Ok(n @ 1..) = s.read(&mut buf).await else {
                        break;
                    };
                    let line = String::from_utf8_lossy(&buf[..n]).trim().to_string();
                    let words: Vec<&str> = line.split(' ').collect();
                    let answer = {
                        let mut st = shared.lock().unwrap();
                        match words[..] {
                            ["+\\get_freq"] => {
                                format!("get_freq:\nFrequency: {}\nRPRT 0\n", st.0)
                            }
                            ["+\\get_mode"] => {
                                format!("get_mode:\nMode: {}\nPassband: 2400\nRPRT 0\n", st.1)
                            }
                            ["+\\set_freq", f] => {
                                st.0 = f.parse().unwrap();
                                format!("set_freq: {f}\nRPRT 0\n")
                            }
                            ["+\\set_mode", "WFM", _] => "set_mode:\nRPRT -1\n".into(),
                            ["+\\set_mode", m, "0"] => {
                                st.1 = m.into();
                                format!("set_mode: {m} 0\nRPRT 0\n")
                            }
                            _ => panic!("no se esperaba {line}"),
                        }
                    };
                    s.write_all(answer.as_bytes()).await.unwrap();
                    left = left.saturating_sub(1);
                    if left == 0 {
                        left = usize::MAX;
                        break;
                    }
                }
            }
        });
        (address, state)
    }

    #[tokio::test]
    async fn reads_and_tunes_a_radio() {
        let (server, state) = radio(3).await;
        let rig = Rig::default();
        let t = rig.read(&server).await.unwrap();
        assert_eq!((t.freq_hz, t.mode), (14_074_000, Some("usb")));
        // En el medio se corta la conexión: se vuelve a conectar solo.
        rig.write(&server, 7_100_000, Mode::Lsb).await.unwrap();
        assert_eq!(*state.lock().unwrap(), (7_100_000, "LSB".to_string()));
        // PKTLSB también es LSB: no se toca el modo que eligió el operador.
        state.lock().unwrap().1 = "PKTLSB".into();
        rig.write(&server, 7_078_000, Mode::Lsb).await.unwrap();
        assert_eq!(*state.lock().unwrap(), (7_078_000, "PKTLSB".to_string()));
        assert_eq!(rig.read(&server).await.unwrap().mode, Some("lsb"));
        let e = rig.write(&server, 98_000_000, Mode::Wfm).await.unwrap_err();
        assert!(e.to_string().contains("-1"));
        assert!(rig.read("127.0.0.1:1").await.is_err());
    }
}
