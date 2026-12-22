//! Protocolo v2 (`/api/v2/ws`): JSON tipado para control y frames binarios con cabecera de 8 bytes.

use crate::AppState;
use crate::clients::{Notice, Visitor};
use crate::decode::ListenMode;
use crate::dsp::DspOutput;
use crate::listener::Listener;
use axum::extract::ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::Response;
use rsdr_core::protocol::*;
use rsdr_core::{Lang, Text, VERSION, text as tr};
use rsdr_dsp::adpcm::AdpcmEncoder;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

/// FFT de la cascada del audio: a 12 kHz, 5,9 Hz por punto (los tonos de FT8 están a 6,25).
const AUDIO_FFT: usize = 2048;
/// dBFS que van de 0 a 255 en esa cascada; el contraste lo ajusta la página.
const AUDIO_DB: (f32, f32) = (-130.0, -10.0);

pub async fn handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let who = Visitor::new(&state, peer, &headers);
    ws.on_upgrade(move |socket| async move {
        if let Err(e) = session(socket, state, who).await {
            tracing::debug!("cliente v2 desconectado: {e:#}");
        }
    })
}

fn error(t: &Text, lang: Lang) -> Message {
    text(&ServerMessage::Error {
        message: t.get(lang).to_string(),
    })
}

fn goodbye(why: crate::clients::Bye, lang: Lang) -> Message {
    text(&ServerMessage::Goodbye {
        message: why.text().get(lang).to_string(),
    })
}

fn text(msg: &ServerMessage) -> Message {
    Message::Text(Utf8Bytes::from(
        serde_json::to_string(msg).expect("serializable"),
    ))
}

fn demod_state(l: &Listener) -> ServerMessage {
    ServerMessage::DemodState {
        mode: l.mode.name().into(),
        offset_hz: l.params.offset_hz.round() as i64,
        low_cut: l.params.low_cut,
        high_cut: l.params.high_cut,
        squelch_db: l.params.squelch_db,
        squelch_auto: l.squelch_auto(),
    }
}

async fn session(mut socket: WebSocket, app: Arc<AppState>, who: Visitor) -> anyhow::Result<()> {
    let clients = app.clients.clone();
    // Configuración vigente al conectar; si se cambia desde la web, la sesión se cierra y el cliente se reconecta.
    let app = app.live();
    // 1. Esperar `hello`.
    let hello = tokio::time::timeout(Duration::from_secs(10), socket.recv()).await?;
    let mut lang = match hello {
        Some(Ok(Message::Text(t))) => match serde_json::from_str::<ClientMessage>(&t)? {
            ClientMessage::Hello {
                protocol,
                lang: client_lang,
                ..
            } => {
                let lang = client_lang
                    .as_deref()
                    .and_then(Lang::parse)
                    .or(app.config.server.language)
                    .unwrap_or_default();
                if protocol != PROTOCOL_VERSION {
                    let msg = tr!(
                        "versión de protocolo {protocol} no soportada (este servidor usa {PROTOCOL_VERSION})",
                        "protocol version {protocol} is not supported (this server uses {PROTOCOL_VERSION})"
                    );
                    socket.send(error(&msg, lang)).await?;
                    return Ok(());
                }
                lang
            }
            _ => anyhow::bail!("se esperaba hello"),
        },
        _ => anyhow::bail!("conexión cerrada antes de hello"),
    };

    let mut seat = match clients.enter(who.ip, who.user, &app.config.access) {
        Ok(seat) => seat,
        Err(why) => {
            socket.send(goodbye(why, lang)).await?;
            return Ok(());
        }
    };
    let chat_on = app.config.access.chat;
    let mut chat = clients.chat_events();

    let modes = crate::decode::mode_list();
    socket
        .send(text(&ServerMessage::Welcome {
            protocol: PROTOCOL_VERSION,
            server: "RustySDR".into(),
            version: VERSION.into(),
            name: app.config.server.name.clone(),
            receivers: app.receivers.iter().map(|r| r.info()).collect(),
            modes,
            chat: chat_on.then(|| clients.chat_history()),
            record_format: app.config.server.record_format,
            station: (&app.config.server).into(),
        }))
        .await?;

    // 2. Suscribirse al primer receptor.
    let (mut l, mut dsp_out) = Listener::new(app.receivers[0].clone(), &app);
    let mut rows = l.rx.attend().await;
    let mut state = l.rx.state();
    state.mark_changed();
    let started = Instant::now();
    // Ahorro de datos: ancho de la pantalla y parte de la banda que muestra.
    let mut screen: Option<(u32, f32, f32)> = None;
    let mut audio_seq = 0u16;
    let mut audio_rate = 0u32;
    let mut adpcm = AdpcmEncoder::default();
    // Cascada chica del audio, en los modos digitales que decodifican el audio.
    let mut spectrum = rsdr_dsp::AudioSpectrum::new(AUDIO_FFT);
    let mut spectrum_seq = 0u16;

    loop {
        tokio::select! {
            notice = seat.notice() => match notice {
                Notice::Idle(seconds) => socket.send(text(&ServerMessage::Idle { seconds })).await?,
                Notice::Bye(why) => {
                    socket.send(goodbye(why, lang)).await?;
                    return Ok(());
                }
            },
            line = chat.recv() => {
                // Los avisos de la administración llegan aunque el chat esté apagado.
                if let Ok(line) = line
                    && (chat_on || line.notice)
                {
                    socket.send(text(&ServerMessage::Chat(line))).await?;
                }
            }
            changed = state.changed() => {
                changed?;
                let s = state.borrow_and_update().clone();
                if let Some(e) = &s.error {
                    socket.send(error(e, lang)).await?;
                }
                socket.send(text(&ServerMessage::ReceiverState {
                    receiver: l.rx.id.clone(),
                    profile: s.profile,
                    center_hz: s.center_hz,
                    sample_rate: s.sample_rate,
                    fft_size: l.rx.fft_size,
                    fft_fps: l.rx.fft_fps,
                    db_min: s.db_min,
                    db_max: s.db_max,
                    waterfall_auto: s.waterfall_auto,
                    device: s.device.clone(),
                    notice: s.notice.as_ref().map(|n| n.get(lang).to_string()),
                })).await?;
                if l.on_receiver_state(s.profile) {
                    socket.send(text(&demod_state(&l))).await?;
                    socket.send(text(&l.decoder_status(lang))).await?;
                }
                l.report(&seat);
            }
            row = rows.recv() => {
                let row = match row {
                    Ok(r) => r,
                    // Cliente lento: se saltan filas de cascada en vez de acumular retraso.
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => return Ok(()),
                };
                if let Some(db) = l.follow_noise(&row.db) {
                    socket.send(text(&ServerMessage::Squelch { db })).await?;
                }
                if matches!(screen, Some((0, ..))) {
                    continue;
                }
                let (min, max) = { let s = state.borrow(); (s.db_min, s.db_max) };
                let header = FrameHeader {
                    kind: FrameKind::Waterfall,
                    flags: screen.is_some() as u8,
                    seq: row.seq as u16,
                    timestamp_ms: started.elapsed().as_millis() as u32,
                };
                let mut bins = rsdr_dsp::quantize_db(&row.db, min, max);
                if let Some((width, lo, span)) = screen {
                    bins = rsdr_dsp::reduce_row(&bins, width as usize, lo, span);
                }
                socket.send(Message::Binary(header.encode(&bins).into())).await?;
            }
            out = dsp_out.recv() => {
                match out {
                    Some(DspOutput::Audio { rate, pcm }) => {
                        if rate == crate::decode::wsjt::RATE && l.decodes_audio() && !matches!(screen, Some((0, ..))) {
                            for row in spectrum.push(&pcm) {
                                spectrum_seq = spectrum_seq.wrapping_add(1);
                                let header = FrameHeader {
                                    kind: FrameKind::SecondaryWaterfall,
                                    flags: 0,
                                    seq: spectrum_seq,
                                    timestamp_ms: started.elapsed().as_millis() as u32,
                                };
                                let bins = rsdr_dsp::quantize_db(&row, AUDIO_DB.0, AUDIO_DB.1);
                                socket.send(Message::Binary(header.encode(&bins).into())).await?;
                            }
                        }
                        let pcm = l.on_audio(rate, pcm);
                        if !l.audio_enabled() {
                            continue;
                        }
                        if rate != audio_rate {
                            audio_rate = rate;
                            adpcm = AdpcmEncoder::default();
                            socket.send(text(&ServerMessage::AudioFormat { codec: "adpcm".into(), sample_rate: rate })).await?;
                        }
                        audio_seq = audio_seq.wrapping_add(1);
                        let header = FrameHeader {
                            kind: FrameKind::Audio,
                            flags: audio_flags::ADPCM,
                            seq: audio_seq,
                            timestamp_ms: started.elapsed().as_millis() as u32,
                        };
                        socket.send(Message::Binary(header.encode(&adpcm.encode_frame(&pcm)).into())).await?;
                    }
                    Some(DspOutput::Level(db)) => {
                        socket.send(text(&ServerMessage::Smeter { db: (db * 10.0).round() / 10.0 })).await?;
                    }
                    Some(DspOutput::NoiseReduction(db)) => {
                        socket.send(text(&ServerMessage::NoiseReduction { db })).await?;
                    }
                    Some(DspOutput::Rds(station)) => {
                        socket.send(text(&ServerMessage::Rds { station })).await?;
                    }
                    Some(DspOutput::Decoded(d)) => {
                        app.spots.add(&d, &l.rx.id);
                        socket.send(text(&ServerMessage::Decoded(d))).await?;
                    }
                    Some(DspOutput::Text { mode, text: t }) => {
                        let mode = mode.name().into();
                        socket.send(text(&ServerMessage::DecodedText { mode, text: t })).await?;
                    }
                    Some(DspOutput::Call(c)) => {
                        socket.send(text(&ServerMessage::Call(*c))).await?;
                    }
                    Some(DspOutput::Signal { mode, on, color }) => {
                        let mode = mode.name().into();
                        socket.send(text(&ServerMessage::Signal { mode, on, color })).await?;
                    }
                    Some(DspOutput::Voice(pcm)) => l.on_voice(&pcm),
                    Some(DspOutput::VoiceProblem(problem)) => {
                        l.on_voice_problem(problem);
                        socket.send(text(&l.decoder_status(lang))).await?;
                    }
                    Some(DspOutput::ImageStart { mode, id, format, width, height }) => {
                        socket.send(text(&ServerMessage::ImageStart {
                            mode: mode.name().into(),
                            id,
                            format: format.into(),
                            width,
                            height,
                        })).await?;
                    }
                    Some(DspOutput::ImageRows { id, y, rgb }) => {
                        let header = FrameHeader {
                            kind: FrameKind::Image,
                            flags: 0,
                            seq: id,
                            timestamp_ms: started.elapsed().as_millis() as u32,
                        };
                        let payload = [&y.to_le_bytes()[..], &rgb].concat();
                        socket.send(Message::Binary(header.encode(&payload).into())).await?;
                    }
                    Some(DspOutput::ImageEnd { mode, id, image }) => {
                        let mode = mode.name().into();
                        socket.send(text(&ServerMessage::ImageEnd { mode, id, image })).await?;
                    }
                    None => {}
                }
            }
            msg = socket.recv() => {
                let Some(msg) = msg else { return Ok(()) };
                let Message::Text(t) = msg? else { continue };
                match serde_json::from_str::<ClientMessage>(&t) {
                    Ok(ClientMessage::SelectProfile { receiver, profile }) => {
                        match app.receiver(&receiver) {
                            Some(r) if r.select_profile(profile) => {
                                if r.id != l.rx.id {
                                    l.switch_receiver(r.clone());
                                    rows = l.rx.attend().await;
                                    state = l.rx.state();
                                }
                                state.mark_changed();
                            }
                            _ => {
                                let msg = tr!(
                                    "perfil {profile} de {receiver:?} no existe",
                                    "profile {profile} of {receiver:?} does not exist"
                                );
                                socket.send(error(&msg, lang)).await?;
                            }
                        }
                    }
                    Ok(ClientMessage::Tune { offset_hz, mode, low_cut, high_cut }) => {
                        match mode.parse::<ListenMode>() {
                            Ok(m) => {
                                let was = l.digital();
                                l.tune(offset_hz as f64, m, low_cut, high_cut);
                                socket.send(text(&demod_state(&l))).await?;
                                if l.digital() != was {
                                    socket.send(text(&l.decoder_status(lang))).await?;
                                }
                                l.report(&seat);
                            }
                            Err(_) => {
                                let msg = tr!("modo desconocido: {mode}", "unknown mode: {mode}");
                                socket.send(error(&msg, lang)).await?;
                            }
                        }
                    }
                    Ok(ClientMessage::SetSquelch { db, auto }) => {
                        l.set_squelch(db, auto);
                        socket.send(text(&demod_state(&l))).await?;
                    }
                    Ok(ClientMessage::SetNoiseReduction { db, auto }) => l.set_noise_reduction(db, auto),
                    Ok(ClientMessage::Audio { enabled }) => {
                        l.set_audio(enabled);
                        l.report(&seat);
                        if enabled {
                            audio_rate = 0; // fuerza reenviar el formato
                        }
                    }
                    Ok(ClientMessage::Waterfall { width, lo, span }) => {
                        screen = width.map(|w| (w, lo, span));
                    }
                    Ok(ClientMessage::VoiceSlot { slot }) => l.set_voice_slot(slot),
                    Ok(ClientMessage::Active) => seat.active(),
                    Ok(ClientMessage::Ping { t }) => socket.send(text(&ServerMessage::Pong { t })).await?,
                    Ok(ClientMessage::SetLang { lang: new }) => {
                        if let Some(new) = Lang::parse(&new) {
                            lang = new;
                            // Vuelve a mandar los textos que dependen del idioma.
                            state.mark_changed();
                            socket.send(text(&l.decoder_status(lang))).await?;
                        }
                    }
                    Ok(ClientMessage::Chat { name, text }) => {
                        if chat_on && let Err(e) = seat.say(&name, &text) {
                            socket.send(error(&e, lang)).await?;
                        }
                    }
                    Ok(ClientMessage::Hello { .. }) => {}
                    Err(e) => {
                        let msg = tr!("mensaje inválido: {e}", "invalid message: {e}");
                        socket.send(error(&msg, lang)).await?;
                    }
                }
            }
        }
    }
}

/// `/api/v2/map/ws`: los spots vigentes al conectar y después cada spot nuevo.
pub async fn map_handler(ws: WebSocketUpgrade, State(state): State<Arc<AppState>>) -> Response {
    ws.on_upgrade(move |socket| async move {
        if let Err(e) = map_session(socket, state).await {
            tracing::debug!("mapa desconectado: {e:#}");
        }
    })
}

async fn map_session(mut socket: WebSocket, app: Arc<AppState>) -> anyhow::Result<()> {
    let live = app.live();
    let mut events = app.spots.subscribe();
    let json = |v: serde_json::Value| Message::Text(Utf8Bytes::from(v.to_string()));
    socket
        .send(json(serde_json::json!({
            "type": "map_init",
            "name": live.config.server.name,
            "station": rsdr_core::protocol::Station::from(&live.config.server),
            "hours": live.config.decoders.map_hours,
            "spots": app.spots.snapshot(),
        })))
        .await?;
    drop(live);
    loop {
        tokio::select! {
            ev = events.recv() => match ev {
                Ok(spot) => socket.send(json(serde_json::json!({ "type": "spot", "spot": spot }))).await?,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return Ok(()),
            },
            msg = socket.recv() => match msg {
                Some(Ok(Message::Close(_))) | None => return Ok(()),
                Some(Err(e)) => return Err(e.into()),
                _ => {}
            },
        }
    }
}
