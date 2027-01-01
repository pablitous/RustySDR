//! Protocolo v2 (`/api/v2/ws`): JSON tipado para control y frames binarios con cabecera de 8 bytes.

use crate::AppState;
use crate::audio::AudioEncoder;
use crate::clients::{Bye, Notice, Visitor};
use crate::decode::ListenMode;
use crate::dsp::DspOutput;
use crate::iq::IqTap;
use crate::listener::Listener;
use crate::rewind::Replay;
use axum::extract::ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::response::Response;
use rsdr_core::config::{AccessConfig, AudioCodec, ProfileChange};
use rsdr_core::protocol::*;
use rsdr_core::{Lang, Text, VERSION, text as tr};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

/// Cada cuánto se cuenta, como mucho, qué escuchan los demás: al girar la perilla cambia muchas veces por segundo.
const TUNED_EVERY: Duration = Duration::from_millis(500);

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

/// Cascada más liviana para los visitantes: menos puntos y menos filas.
struct Light {
    width: u32,
    fps: u32,
    /// Filas que se le deben, en partes de `fft_fps`.
    credit: u32,
    /// Lo más fuerte de las filas salteadas, para que no se pierda una señal corta.
    peak: Vec<f32>,
}

impl Light {
    fn new((width, fps): (u32, u32)) -> Self {
        Self {
            width,
            fps,
            credit: 0,
            peak: Vec::new(),
        }
    }

    /// Suma una fila; devuelve la que hay que mandar, si ya toca.
    fn push(&mut self, row: &[f32], fft_fps: u32) -> Option<Vec<f32>> {
        if self.peak.len() == row.len() {
            for (p, x) in self.peak.iter_mut().zip(row) {
                *p = p.max(*x);
            }
        } else {
            self.peak = row.to_vec();
        }
        self.credit += self.fps.min(fft_fps);
        if self.credit < fft_fps {
            return None;
        }
        self.credit -= fft_fps;
        Some(std::mem::take(&mut self.peak))
    }

    /// Qué mandar de cada fila, según lo que pidió el navegador.
    fn screen(&self, asked: Option<(u32, f32, f32)>) -> (u32, f32, f32) {
        let (width, lo, span) = asked.unwrap_or((self.width, 0.0, 1.0));
        (width.min(self.width), lo, span)
    }
}

fn goodbye(why: Bye, lang: Lang, access: &AccessConfig) -> Message {
    text(&ServerMessage::Goodbye {
        message: why.text().get(lang).to_string(),
        opens: (why == Bye::Closed).then(|| access.opens_at(crate::decode::wsjt::now_ms())),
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

/// Cómo quedó el IQ crudo: empezó, o no se puede.
fn iq_state(iq: Option<&IqTap>, rx: &crate::ReceiverHandle, lang: Lang) -> Message {
    text(&match iq {
        Some(i) => ServerMessage::IqStart {
            freq: i.freq,
            rate: i.rate,
            time: rx.clock(),
        },
        None => {
            let why = tr!(
                "La grabación de IQ terminó: ese ancho no entra en la banda que se está recibiendo.",
                "The IQ recording ended: that width does not fit in the band being received."
            );
            ServerMessage::IqEnd {
                message: why.get(lang).to_string(),
            }
        }
    })
}

/// Cambió la banda, o el momento que se escucha: sigue en otro archivo, si la frecuencia todavía entra.
fn restart_iq(iq: &mut Option<IqTap>, rx: &crate::ReceiverHandle, lang: Lang) -> Message {
    *iq = iq.take().and_then(|i| IqTap::start(rx, i.freq, i.rate));
    iq_state(iq.as_ref(), rx, lang)
}

/// Menos que esto es lo mismo que en vivo (ms).
const LIVE: i64 = 2_000;

fn rewind_state(live: &crate::ReceiverHandle, replay: Option<&Replay>) -> Message {
    let now = crate::decode::wsjt::now_ms();
    text(&ServerMessage::Rewind {
        available: (live.history.available(now) / 1000) as u32,
        delay: replay.map(|r| r.delay() as f64 / 1000.0),
    })
}

async fn session(mut socket: WebSocket, app: Arc<AppState>, who: Visitor) -> anyhow::Result<()> {
    let clients = app.clients.clone();
    // Configuración vigente al conectar; si se cambia desde la web, la sesión se cierra y el cliente se reconecta.
    let app = app.live();
    // 1. Esperar `hello`.
    let hello = tokio::time::timeout(Duration::from_secs(10), socket.recv()).await?;
    let (mut lang, codecs) = match hello {
        Some(Ok(Message::Text(t))) => match serde_json::from_str::<ClientMessage>(&t)? {
            ClientMessage::Hello {
                protocol,
                lang: client_lang,
                codecs,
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
                (lang, codecs)
            }
            _ => anyhow::bail!("se esperaba hello"),
        },
        _ => anyhow::bail!("conexión cerrada antes de hello"),
    };

    let access = &app.config.access;
    if !who.allowed {
        socket.send(text(&ServerMessage::Locked)).await?;
        return Ok(());
    }
    let guest = who.user.is_none();
    let mut seat = match clients.enter(who.ip, who.user, access) {
        Ok(seat) => seat,
        Err(why) => {
            socket.send(goodbye(why, lang, access)).await?;
            return Ok(());
        }
    };
    let iq_khz = if guest && !app.config.server.iq_public {
        0
    } else {
        app.config.server.iq_khz
    };
    let chat_on = app.config.access.chat;
    let mut chat = clients.chat_events();
    let mut moves = clients.moves();
    moves.mark_changed();
    let mut tuned = None;
    let mut tuned_tick = tokio::time::interval(TUNED_EVERY);
    tuned_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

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
            profile_change: if guest {
                access.profile_change
            } else {
                ProfileChange::Everyone
            },
            light_waterfall: guest && access.waterfall.limits().is_some(),
            iq_khz,
            greeting: Some(access.welcome.trim().to_string()).filter(|w| !w.is_empty()),
        }))
        .await?;

    // 2. Suscribirse al primer receptor.
    let (mut l, mut dsp_out) = Listener::new(app.receivers[0].clone(), &app);
    let mut rows = l.rx.attend().await;
    let mut state = l.rx.state();
    state.mark_changed();
    // El receptor en vivo, aunque se esté oyendo otro momento.
    let mut live = l.rx.clone();
    let mut replay: Option<Replay> = None;
    let mut rewind_tick = tokio::time::interval(Duration::from_secs(2));
    let started = Instant::now();
    // Ahorro de datos: ancho de la pantalla y parte de la banda que muestra.
    let mut screen: Option<(u32, f32, f32)> = None;
    let mut light = access.waterfall.limits().filter(|_| guest).map(Light::new);
    let mut audio_seq = 0u16;
    let mut audio_rate = 0u32;
    let codec = match app.config.server.audio_codec {
        AudioCodec::Opus if !codecs.iter().any(|c| c == "opus") => AudioCodec::Adpcm,
        c => c,
    };
    let quality = app.config.server.audio_quality;
    let mut encoder = AudioEncoder::new(codec, quality, 12_000);
    // Cascada chica del audio, en los modos digitales que decodifican el audio.
    let mut spectrum = rsdr_dsp::AudioSpectrum::new(AUDIO_FFT);
    let mut spectrum_seq = 0u16;
    let mut iq: Option<IqTap> = None;
    let mut iq_seq = 0u16;

    loop {
        tokio::select! {
            notice = seat.notice() => match notice {
                Notice::Idle(seconds) => socket.send(text(&ServerMessage::Idle { seconds })).await?,
                Notice::Closing(seconds) => socket.send(text(&ServerMessage::Closing { seconds })).await?,
                Notice::Bye(why) => {
                    socket.send(goodbye(why, lang, access)).await?;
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
            _ = tuned_tick.tick(), if access.show_tuning => {
                if moves.has_changed()? {
                    moves.mark_unchanged();
                    let others = seat.tuned_others();
                    if tuned.as_ref() != Some(&others) {
                        socket.send(text(&ServerMessage::Tuned { others: others.clone() })).await?;
                        tuned = Some(others);
                    }
                }
            }
            changed = state.changed() => {
                changed?;
                let s = state.borrow_and_update().clone();
                // Lo guardado era del perfil anterior.
                if replay.is_some() && l.profile() != Some(s.profile) {
                    rows = live.subscribe_rows();
                    l.switch_moment(live.clone());
                    replay = None;
                    socket.send(rewind_state(&live, None)).await?;
                }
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
                if iq.as_ref().is_some_and(|i| !i.same_band(s.center_hz, s.sample_rate)) {
                    socket.send(restart_iq(&mut iq, &l.rx, lang)).await?;
                }
            }
            piece = async { iq.as_mut().expect("hay IQ").next().await }, if iq.is_some() => {
                let Some(piece) = piece else {
                    socket.send(restart_iq(&mut iq, &l.rx, lang)).await?;
                    continue;
                };
                iq_seq = iq_seq.wrapping_add(1);
                let header = FrameHeader {
                    kind: FrameKind::Iq,
                    flags: piece.gap as u8,
                    seq: iq_seq,
                    timestamp_ms: started.elapsed().as_millis() as u32,
                };
                socket.send(Message::Binary(header.encode(&piece.samples).into())).await?;
            }
            _ = rewind_tick.tick(), if live.history.enabled() => {
                if replay.as_ref().is_some_and(Replay::ended) {
                    rows = live.subscribe_rows();
                    l.switch_moment(live.clone());
                    replay = None;
                }
                socket.send(rewind_state(&live, replay.as_ref())).await?;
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
                let light_row = match &mut light {
                    Some(l_) => match l_.push(&row.db, l.rx.fft_fps) {
                        Some(row) => Some(row),
                        None => continue,
                    },
                    None => None,
                };
                let db = light_row.as_deref().unwrap_or(&row.db);
                let screen = light.as_ref().map(|l| l.screen(screen)).or(screen);
                let (min, max) = { let s = state.borrow(); (s.db_min, s.db_max) };
                let header = FrameHeader {
                    kind: FrameKind::Waterfall,
                    flags: screen.is_some() as u8,
                    seq: row.seq as u16,
                    timestamp_ms: started.elapsed().as_millis() as u32,
                };
                let mut bins = rsdr_dsp::quantize_db(db, min, max);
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
                            encoder = AudioEncoder::new(codec, quality, rate);
                            socket.send(text(&ServerMessage::AudioFormat { codec: encoder.name().into(), sample_rate: rate })).await?;
                        }
                        for frame in encoder.push(&pcm) {
                            audio_seq = audio_seq.wrapping_add(1);
                            let header = FrameHeader {
                                kind: FrameKind::Audio,
                                flags: encoder.flag(),
                                seq: audio_seq,
                                timestamp_ms: started.elapsed().as_millis() as u32,
                            };
                            socket.send(Message::Binary(header.encode(&frame).into())).await?;
                        }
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
                    Some(DspOutput::Decoded(mut d)) => {
                        match &replay {
                            // Lo de antes ya se contó, o llega tarde para el mapa y los reportes.
                            Some(r) => {
                                if d.time > l.rx.clock() + 1_000 {
                                    d.time -= r.delay();
                                }
                            }
                            None => {
                                app.spots.add(&d, &l.rx.id);
                            }
                        }
                        socket.send(text(&ServerMessage::Decoded(d))).await?;
                    }
                    Some(DspOutput::Text { mode, text: t }) => {
                        let mode = mode.name().into();
                        socket.send(text(&ServerMessage::DecodedText { mode, text: t })).await?;
                    }
                    Some(DspOutput::Call(c)) => {
                        socket.send(text(&ServerMessage::Call(*c))).await?;
                    }
                    Some(DspOutput::Signal { mode, on, color, cell }) => {
                        let mode = mode.name().into();
                        socket.send(text(&ServerMessage::Signal { mode, on, color, cell })).await?;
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
                        let r = app.receiver(&receiver);
                        if let Some(r) = r
                            && let Err(why) = seat.may_select(access.profile_change, r, profile)
                        {
                            socket.send(error(&why, lang)).await?;
                            continue;
                        }
                        match r {
                            Some(r) if r.select_profile(profile) => {
                                if r.id != l.rx.id {
                                    replay = None;
                                    l.switch_receiver(r.clone());
                                    if let Some(i) = &mut iq {
                                        i.outdate();
                                    }
                                    live = r.clone();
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
                    Ok(ClientMessage::Rewind { seconds }) => {
                        let ago = seconds.filter(|s| s.is_finite()).map_or(0, |s| (s * 1000.0) as i64);
                        // Se suelta al final: es lo que mantiene encendido el receptor.
                        let before = replay.take();
                        if ago >= LIVE && live.history.enabled() {
                            replay = Replay::start(&live, ago);
                        }
                        if before.is_some() || replay.is_some() {
                            let rx = replay.as_ref().map_or(&live, |r| &r.rx).clone();
                            rows = rx.subscribe_rows();
                            l.switch_moment(rx);
                            socket.send(rewind_state(&live, replay.as_ref())).await?;
                            if iq.is_some() {
                                socket.send(restart_iq(&mut iq, &l.rx, lang)).await?;
                            }
                        }
                    }
                    Ok(ClientMessage::Iq { rate: None, .. }) => iq = None,
                    Ok(ClientMessage::Iq { freq, rate: Some(rate) }) => {
                        iq = None;
                        if IqTap::allowed(rate, iq_khz) {
                            iq = IqTap::start(&l.rx, freq, rate);
                        }
                        socket.send(iq_state(iq.as_ref(), &l.rx, lang)).await?;
                    }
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
pub async fn map_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    ws.on_upgrade(move |socket| async move {
        if let Err(e) = map_session(socket, state, headers).await {
            tracing::debug!("mapa desconectado: {e:#}");
        }
    })
}

async fn map_session(
    mut socket: WebSocket,
    app: Arc<AppState>,
    headers: HeaderMap,
) -> anyhow::Result<()> {
    if !crate::admin::may_listen(&app, &headers) {
        socket.send(text(&ServerMessage::Locked)).await?;
        return Ok(());
    }
    let live = app.live();
    let mut events = app.spots.subscribe();
    let json = |v: serde_json::Value| Message::Text(Utf8Bytes::from(v.to_string()));
    socket
        .send(json(serde_json::json!({
            "type": "map_init",
            "name": live.config.server.name,
            "station": rsdr_core::protocol::Station::from(&live.config.server),
            "hours": live.config.decoders.map_hours,
            "map_style": live.config.decoders.map_style,
            "carto_key": live.config.decoders.carto_key,
            "stadia_key": live.config.decoders.stadia_key,
            "spots": app.spots.snapshot(),
        })))
        .await?;
    drop(live);
    loop {
        tokio::select! {
            ev = events.recv() => match ev {
                // Pudieron poner una contraseña después de que entrara.
                Ok(_) if !crate::admin::may_listen(&app, &headers) => {
                    socket.send(text(&ServerMessage::Locked)).await?;
                    return Ok(());
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_waterfall_keeps_short_signals() {
        let mut l = Light::new((512, 5));
        let sent: Vec<_> = (0..100)
            .filter_map(|i| {
                let mut row = vec![-90.0; 8];
                if i == 42 {
                    row[3] = -20.0;
                }
                l.push(&row, 25)
            })
            .collect();
        assert_eq!(sent.len(), 20);
        assert_eq!(sent.iter().filter(|r| r[3] == -20.0).count(), 1);
        // El receptor ya va más lento que el límite: pasan todas.
        let mut l = Light::new((512, 5));
        assert_eq!((0..9).filter_map(|_| l.push(&[0.0], 3)).count(), 9);
        // El navegador puede pedir menos, no más.
        assert_eq!(l.screen(None), (512, 0.0, 1.0));
        assert_eq!(l.screen(Some((3000, 0.2, 0.1))), (512, 0.2, 0.1));
        assert_eq!(l.screen(Some((300, 0.0, 1.0))).0, 300);
    }
}
