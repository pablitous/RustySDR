//! Compatibilidad con el protocolo WebSocket de OpenWebRX+ (`/ws/`), para clientes existentes.
//!
//! Handshake de texto `SERVER DE CLIENT ... type=receiver`, mensajes JSON `{type, value}`
//! y frames binarios cuyo primer byte es el tipo: 0x01 = FFT en `f32`, 0x02 = audio PCM de 16 bits
//! a 12 kHz y 0x04 = audio "HD" a 48 kHz (WFM). Todo sin comprimir (`*_compression: none`).

use crate::clients::{Notice, Visitor};
use crate::decode::ListenMode;
use crate::dsp::DspOutput;
use crate::listener::Listener;
use crate::{AppState, ReceiverHandle};
use axum::Json;
use axum::extract::ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::Response;
use rsdr_core::VERSION;
use rsdr_dsp::Mode;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

pub async fn handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let who = Visitor::new(&state, peer, &headers);
    ws.on_upgrade(move |socket| async move {
        if let Err(e) = session(socket, state, who).await {
            tracing::debug!("cliente OpenWebRX desconectado: {e:#}");
        }
    })
}

/// Resumen compatible con el `/status.json` de OpenWebRX, usado por listados públicos de receptores.
pub async fn status_json(State(app): State<Arc<AppState>>) -> Json<Value> {
    let app = app.live();
    let s = &app.config.server;
    let mut receiver = json!({ "name": s.name });
    if let Some(loc) = &s.location {
        receiver["gps"] = json!({ "lat": loc.lat, "lon": loc.lon });
        receiver["location"] = json!(loc.place);
        if let Some(m) = loc.altitude_m {
            receiver["asl"] = json!(m.round() as i64);
        }
    }
    let sdrs: Vec<Value> = app
        .receivers
        .iter()
        .map(|r| {
            json!({
                "name": r.name,
                "type": "RustySDR",
                "profiles": r.profiles.iter().map(|p| json!({
                    "name": p.name,
                    "center_freq": p.center.0,
                    "sample_rate": p.sample_rate.0,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Json(json!({
        "receiver": receiver,
        "max_clients": app.config.access.max_clients,
        "version": format!("rsdr-{VERSION}"),
        "sdrs": sdrs,
    }))
}

fn send_json(kind: &str, value: Value) -> Message {
    Message::Text(Utf8Bytes::from(
        json!({ "type": kind, "value": value }).to_string(),
    ))
}

fn config_message(rx: &ReceiverHandle) -> Message {
    let s = rx.state().borrow().clone();
    let p = &rx.profiles[s.profile];
    send_json(
        "config",
        json!({
            "waterfall_levels": { "min": s.db_min, "max": s.db_max },
            "samp_rate": s.sample_rate,
            "center_freq": s.center_hz,
            "start_freq": s.center_hz,
            "start_offset_freq": 0,
            "start_mod": p.mode,
            "fft_size": rx.fft_size,
            "fft_compression": "none",
            "audio_compression": "none",
            "sdr_id": rx.id,
            "profile_id": s.profile.to_string(),
            "tuning_step": 1000,
        }),
    )
}

fn details(s: &rsdr_core::config::ServerConfig) -> Value {
    let mut out = json!({ "receiver_name": s.name });
    if let Some(l) = &s.location {
        out["receiver_location"] = json!(l.place);
        out["receiver_gps"] = json!({ "lat": l.lat, "lon": l.lon });
        out["locator"] = json!(crate::decode::locator::from_lat_lon(l.lat, l.lon));
        if let Some(m) = l.altitude_m {
            out["receiver_asl"] = json!(m.round() as i64);
        }
    }
    out
}

async fn session(mut socket: WebSocket, app: Arc<AppState>, who: Visitor) -> anyhow::Result<()> {
    let clients = app.clients.clone();
    // Configuración vigente al conectar; si se cambia desde la web, la sesión se cierra y el cliente se reconecta.
    let app = app.live();
    let first = tokio::time::timeout(Duration::from_secs(10), socket.recv()).await?;
    let Some(Ok(Message::Text(hs))) = first else {
        anyhow::bail!("sin handshake")
    };
    let Some(rest) = hs.strip_prefix("SERVER DE CLIENT") else {
        anyhow::bail!("handshake inválido")
    };
    if !rest.split_whitespace().any(|kv| kv == "type=receiver") {
        // type=map y otros llegan en fases posteriores.
        anyhow::bail!("tipo de conexión no soportado todavía: {rest}");
    }
    anyhow::ensure!(who.allowed, "falta la contraseña para escuchar");
    let access = &app.config.access;
    // Su protocolo siempre lleva la fila entera: solo se pueden saltear.
    let guest = who.user.is_none();
    let light = access.waterfall.limits().filter(|_| guest);
    let mut credit = 0;
    let mut seat = clients
        .enter(who.ip, who.user, access)
        .map_err(|why| anyhow::anyhow!("{}", why.text()))?;
    socket
        .send(Message::Text(Utf8Bytes::from(format!(
            "CLIENT DE SERVER server=RustySDR version={VERSION}"
        ))))
        .await?;

    let profiles: Vec<Value> = app
        .receivers
        .iter()
        .flat_map(|r| {
            r.profiles
                .iter()
                .enumerate()
                .map(move |(i, p)| json!({ "id": format!("{}|{}", r.id, i), "name": format!("{} {}", r.name, p.name) }))
        })
        .collect();
    socket
        .send(send_json("profiles", Value::Array(profiles)))
        .await?;
    socket
        .send(send_json("receiver_details", details(&app.config.server)))
        .await?;

    let modes: Vec<Value> = Mode::ALL
        .iter()
        .map(|m| {
            let (lo, hi) = m.default_passband();
            json!({
                "modulation": m.name(),
                "name": m.name().to_uppercase(),
                "type": "analog",
                "requirements": [],
                "squelch": true,
                "bandpass": { "low_cut": lo, "high_cut": hi },
            })
        })
        .collect();
    socket.send(send_json("modes", Value::Array(modes))).await?;

    let (mut l, mut dsp_out) = Listener::new(app.receivers[0].clone(), &app);
    let mut rows = l.rx.attend().await;
    let mut state = l.rx.state();
    state.mark_changed();

    loop {
        tokio::select! {
            notice = seat.notice() => {
                // Su protocolo no tiene cómo avisar antes.
                let Notice::Bye(why) = notice else { continue };
                tracing::debug!("cliente OpenWebRX: {}", why.text());
                return Ok(());
            }
            changed = state.changed() => {
                changed?;
                let profile = state.borrow_and_update().profile;
                l.on_receiver_state(profile);
                l.report(&seat);
                socket.send(config_message(&l.rx)).await?;
            }
            out = dsp_out.recv() => {
                match out {
                    Some(DspOutput::Voice(pcm)) => l.on_voice(&pcm),
                    Some(DspOutput::Audio { rate, pcm }) => {
                        let pcm = l.on_audio(rate, pcm);
                        if !l.audio_enabled() {
                            continue;
                        }
                        let kind = if rate == 48_000 { 0x04 } else { 0x02 };
                        let mut msg = Vec::with_capacity(1 + pcm.len() * 2);
                        msg.push(kind);
                        for s in pcm {
                            msg.extend_from_slice(&s.to_le_bytes());
                        }
                        socket.send(Message::Binary(msg.into())).await?;
                    }
                    // OpenWebRX envía el nivel en potencia lineal.
                    Some(DspOutput::Level(db)) => socket.send(send_json("smeter", json!(10f32.powf(db / 10.0)))).await?,
                    // El protocolo de OpenWebRX tiene su propio formato para estos mensajes: por ahora solo v2.
                    _ => {}
                }
            }
            row = rows.recv() => {
                let row = match row {
                    Ok(r) => r,
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => return Ok(()),
                };
                if let Some((_, fps)) = light {
                    credit += fps.min(l.rx.fft_fps);
                    if credit < l.rx.fft_fps {
                        continue;
                    }
                    credit -= l.rx.fft_fps;
                }
                let mut out = Vec::with_capacity(1 + row.db.len() * 4);
                out.push(0x01);
                for v in &row.db {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                socket.send(Message::Binary(out.into())).await?;
            }
            msg = socket.recv() => {
                let Some(msg) = msg else { return Ok(()) };
                let Message::Text(t) = msg? else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
                // No avisa que hay alguien: vale cualquier cosa que haga.
                seat.active();
                match v["type"].as_str() {
                    Some("selectprofile") => {
                        let Some(id) = v["params"]["profile"].as_str() else { continue };
                        let Some((sdr, prof)) = id.split_once('|') else { continue };
                        let (Some(r), Ok(i)) = (app.receiver(sdr), prof.parse::<usize>()) else { continue };
                        if seat.may_select(access.profile_change, r, i).is_err() {
                            continue;
                        }
                        if r.select_profile(i) && r.id != l.rx.id {
                            l.switch_receiver(r.clone());
                            rows = l.rx.attend().await;
                            state = l.rx.state();
                            state.mark_changed();
                        }
                    }
                    Some("dspcontrol") => {
                        let p = &v["params"];
                        let mode = p["mod"].as_str().and_then(|m| m.parse::<Mode>().ok()).map(ListenMode::analog).unwrap_or(l.mode);
                        let offset = p["offset_freq"].as_f64().unwrap_or(l.params.offset_hz);
                        let low = p["low_cut"].as_f64().map(|x| x as i32);
                        let high = p["high_cut"].as_f64().map(|x| x as i32);
                        if p.is_object() && (p.get("mod").is_some() || p.get("offset_freq").is_some() || low.is_some() || high.is_some()) {
                            l.tune(offset, mode, low, high);
                            l.report(&seat);
                        }
                        if let Some(sq) = p["squelch_level"].as_f64() {
                            // OpenWebRX usa -150 para "squelch abierto".
                            l.set_squelch((sq > -150.0).then_some(sq as f32), false);
                        }
                        if v["action"] == "start" {
                            l.set_audio(true);
                            l.report(&seat);
                        }
                    }
                    // connectionproperties (tasas de audio), chat, etc.: el audio va siempre a 12/48 kHz.
                    _ => {}
                }
            }
        }
    }
}
