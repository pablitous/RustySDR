//! Un hilo por receptor: lee IQ del dispositivo, calcula la cascada una sola vez y
//! reparte tanto las filas de cascada como los bloques IQ (para la demodulación de cada oyente).

use crate::decode::ListenMode;
use crate::decode::wsjt::now_ms;
use crate::persist::{LastState, StateFile, Tuning};
use crate::rewind::History;
use num_complex::Complex32;
use rsdr_core::Config;
use rsdr_core::config::{Profile, ReceiverConfig};
use rsdr_core::protocol::{ProfileInfo, ReceiverInfo};
use rsdr_device::DeviceOptions;
use rsdr_dsp::{Mode, WaterfallFft};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch};

/// Máximo de FFT promediadas por fila; el resto de las muestras no se usa para la cascada.
const MAX_FFTS_PER_ROW: u32 = 16;

/// Cuánto se espera después de que se va la última persona para pasar al segundo plano: quien
/// recarga la página no lo interrumpe.
const GRACE: Duration = Duration::from_secs(30);

/// Una fila de cascada en dBFS.
pub struct Row {
    pub seq: u32,
    pub db: Vec<f32>,
}

/// Arma las filas de la cascada: hasta `MAX_FFTS_PER_ROW` FFT por fila, una cada 1/fps segundos.
pub struct Rows {
    fft: WaterfallFft,
    size: usize,
    fps: u32,
    seq: u32,
    since: u64,
}

impl Rows {
    pub fn new(size: usize, fps: u32) -> Self {
        Self {
            fft: WaterfallFft::new(size),
            size,
            fps,
            seq: 0,
            since: 0,
        }
    }

    /// Empieza de nuevo: lo que sigue es de otra frecuencia.
    fn restart(&mut self) {
        self.since = 0;
    }

    pub fn push(&mut self, samples: &[Complex32], rate: u64, mut out: impl FnMut(Row)) {
        let per_row = (rate / self.fps as u64).max(self.size as u64);
        for chunk in samples.chunks_exact(self.size) {
            if self.fft.pending() < MAX_FFTS_PER_ROW {
                self.fft.push(chunk);
            }
            self.since += self.size as u64;
            if self.since >= per_row {
                self.since -= per_row;
                if let Some(db) = self.fft.take_row() {
                    self.seq = self.seq.wrapping_add(1);
                    out(Row { seq: self.seq, db });
                }
            }
        }
    }
}

/// Un bloque de muestras IQ (unos 20 ms) para los demoduladores.
pub struct IqBlock {
    pub sample_rate: u64,
    pub samples: Vec<Complex32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RxState {
    pub profile: usize,
    /// El perfil es el del segundo plano, y no el que eligieron los oyentes.
    pub background: bool,
    /// Una tarea programada fijó el perfil: no se puede cambiar.
    pub reserved: bool,
    pub center_hz: u64,
    pub sample_rate: u64,
    /// Rango de niveles para pintar la cascada.
    pub db_min: f32,
    pub db_max: f32,
    pub waterfall_auto: bool,
    pub device: String,
    pub notice: Option<rsdr_core::Text>,
    pub error: Option<rsdr_core::Text>,
}

enum Ctl {
    SelectProfile(usize),
    /// Perfil para cuando no hay nadie.
    Background(Option<usize>),
    /// Perfil que va sí o sí, aunque haya gente en otro.
    Reserve(Option<usize>),
    Shutdown,
}

pub struct ReceiverHandle {
    pub id: String,
    pub name: String,
    pub profiles: Vec<Profile>,
    pub fft_size: usize,
    pub fft_fps: u32,
    rows: broadcast::Sender<Arc<Row>>,
    iq: broadcast::Sender<Arc<IqBlock>>,
    state: watch::Receiver<RxState>,
    ctl: mpsc::Sender<Ctl>,
    /// Perfil que eligieron los oyentes.
    chosen: Arc<AtomicUsize>,
    thread: Mutex<Option<JoinHandle<()>>>,
    saved: Arc<StateFile>,
    /// Los últimos minutos, para volver atrás.
    pub history: Arc<History>,
    /// Cuánto hace que pasó lo que entrega (ms). En vivo, 0.
    delay: Arc<AtomicI64>,
}

impl ReceiverHandle {
    /// El mismo receptor, con la señal de otro momento.
    pub fn delayed(
        &self,
        rows: broadcast::Sender<Arc<Row>>,
        iq: broadcast::Sender<Arc<IqBlock>>,
        delay: Arc<AtomicI64>,
    ) -> Self {
        Self {
            id: self.id.clone(),
            name: self.name.clone(),
            profiles: self.profiles.clone(),
            fft_size: self.fft_size,
            fft_fps: self.fft_fps,
            rows,
            iq,
            state: self.state.clone(),
            ctl: self.ctl.clone(),
            chosen: self.chosen.clone(),
            thread: Mutex::new(None),
            saved: self.saved.clone(),
            history: self.history.clone(),
            delay,
        }
    }

    /// Cuándo se recibió lo que está entregando ahora (ms desde 1970).
    pub fn clock(&self) -> i64 {
        crate::decode::wsjt::now_ms() - self.delay.load(Ordering::Relaxed)
    }

    pub fn subscribe_rows(&self) -> broadcast::Receiver<Arc<Row>> {
        self.rows.subscribe()
    }

    pub fn start(
        cfg: ReceiverConfig,
        config: &Config,
        saved: Arc<StateFile>,
    ) -> anyhow::Result<Arc<Self>> {
        let server = &config.server;
        let (rows, _) = broadcast::channel(8);
        let (iq, _) = broadcast::channel(16);
        let history = Arc::new(History::new(crate::rewind::limit(config)));
        // Arranca en el último perfil usado, si todavía existe con el mismo nombre.
        let start_profile = saved
            .get(&cfg.id)
            .filter(|s| {
                cfg.profiles
                    .get(s.profile)
                    .is_some_and(|p| p.name == s.profile_name)
            })
            .map(|s| s.profile)
            .unwrap_or(0);
        let first = &cfg.profiles[start_profile];
        let (db_min, db_max) = first.waterfall_levels();
        let (state_tx, state) = watch::channel(RxState {
            profile: start_profile,
            background: false,
            reserved: false,
            center_hz: first.center.0,
            sample_rate: first.sample_rate.0,
            db_min,
            db_max,
            waterfall_auto: first.waterfall_auto,
            device: String::new(),
            notice: None,
            error: None,
        });
        let (ctl, ctl_rx) = mpsc::channel();
        let chosen = Arc::new(AtomicUsize::new(start_profile));
        let handle = Arc::new(Self {
            id: cfg.id.clone(),
            name: cfg.name.clone().unwrap_or_else(|| cfg.id.clone()),
            profiles: cfg.profiles.clone(),
            fft_size: server.fft_size,
            fft_fps: server.fft_fps,
            rows: rows.clone(),
            iq: iq.clone(),
            state,
            ctl,
            chosen: chosen.clone(),
            thread: Mutex::new(None),
            saved: saved.clone(),
            history: history.clone(),
            delay: Arc::default(),
        });
        let worker = Worker {
            cfg,
            fft_size: server.fft_size,
            fps: server.fft_fps,
            rows,
            iq,
            state: state_tx,
            ctl: ctl_rx,
            start_profile,
            reset: config.access.reset_profile,
            chosen,
            saved,
            history,
        };
        let thread = std::thread::Builder::new()
            .name(format!("rx-{}", handle.id))
            .spawn(move || worker.run())?;
        *handle.thread.lock().unwrap() = Some(thread);
        Ok(handle)
    }

    /// Detiene el hilo y libera el dispositivo (bloquea hasta 5 s). Los oyentes conectados
    /// ven cerrarse su sesión y el cliente se reconecta a la configuración nueva.
    pub fn shutdown(&self) {
        let _ = self.ctl.send(Ctl::Shutdown);
        let Some(t) = self.thread.lock().unwrap().take() else {
            return;
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !t.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        if t.is_finished() {
            let _ = t.join();
        } else {
            tracing::warn!("receptor {}: el hilo no terminó a tiempo", self.id);
        }
    }

    /// Squelch inicial del perfil.
    pub fn profile_squelch(&self, index: usize) -> Option<f32> {
        self.profiles.get(index).and_then(|p| p.squelch)
    }

    /// Desplazamiento inicial (Hz respecto del centro) al elegir el perfil.
    pub fn profile_start_offset(&self, index: usize) -> f64 {
        self.profiles
            .get(index)
            .and_then(|p| p.start_freq.map(|f| f.0 as f64 - p.center.0 as f64))
            .unwrap_or(0.0)
    }

    /// Llega un oyente: devuelve la cascada, con el receptor ya en el perfil de los oyentes si
    /// estaba en segundo plano.
    pub async fn attend(&self) -> broadcast::Receiver<Arc<Row>> {
        let rows = self.rows.subscribe();
        let mut state = self.state.clone();
        let ready = state.wait_for(|s| !s.background);
        // Si el dispositivo no responde se sigue igual: el error se ve en la interfaz.
        let _ = tokio::time::timeout(Duration::from_secs(4), ready).await;
        // Sin las filas que hayan quedado del otro perfil.
        rows.resubscribe()
    }

    /// Qué perfil escuchar cuando no hay nadie.
    pub fn set_background(&self, profile: Option<usize>) {
        let _ = self.ctl.send(Ctl::Background(profile));
    }

    /// Fija el perfil aunque haya gente. Al soltarlo (`None`) vuelve el que eligieron.
    pub fn reserve(&self, profile: Option<usize>) {
        let _ = self.ctl.send(Ctl::Reserve(profile));
    }

    pub fn subscribe_iq(&self) -> broadcast::Receiver<Arc<IqBlock>> {
        self.iq.subscribe()
    }

    pub fn state(&self) -> watch::Receiver<RxState> {
        self.state.clone()
    }

    pub fn listeners(&self) -> usize {
        self.rows.receiver_count()
    }

    pub fn select_profile(&self, index: usize) -> bool {
        let Some(p) = self.profiles.get(index) else {
            return false;
        };
        if self.ctl.send(Ctl::SelectProfile(index)).is_err() {
            return false;
        }
        if self.chosen.swap(index, Ordering::Relaxed) != index {
            self.saved.update(&self.id, |s| {
                s.profile = index;
                s.profile_name = p.name.clone();
                s.tuning = None;
            });
        }
        true
    }

    /// Guarda la sintonía de quien acaba de usar el receptor.
    pub fn remember(&self, profile: usize, tuning: Tuning) {
        // En un pase de satélite o una grabación el perfil no lo eligió nadie: al terminar se
        // vuelve al de antes, con la frecuencia que tenía.
        if self.chosen.load(Ordering::Relaxed) != profile {
            return;
        }
        let name = self
            .profiles
            .get(profile)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        self.saved.update(&self.id, |s| {
            s.profile = profile;
            s.profile_name = name;
            s.tuning = Some(tuning);
        });
    }

    /// La última sintonía guardada para ese perfil, si la hay.
    pub fn last_tuning(&self, profile: usize) -> Option<Tuning> {
        let s = self.saved.get(&self.id)?;
        let name = &self.profiles.get(profile)?.name;
        if s.profile != profile || &s.profile_name != name {
            return None;
        }
        s.tuning
    }

    /// Modo inicial del perfil (si el texto de la configuración no es un modo válido, NFM).
    pub fn profile_mode(&self, index: usize) -> ListenMode {
        self.profiles
            .get(index)
            .and_then(|p| p.mode.parse().ok())
            .unwrap_or(ListenMode::analog(Mode::Nfm))
    }

    pub fn info(&self) -> ReceiverInfo {
        ReceiverInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            profiles: self
                .profiles
                .iter()
                .map(|p| ProfileInfo {
                    name: p.name.clone(),
                    center_hz: p.center.0,
                    sample_rate: p.sample_rate.0,
                    mode: p.mode.clone(),
                    tuning_step: p.tuning_step,
                })
                .collect(),
        }
    }
}

struct Worker {
    cfg: ReceiverConfig,
    fft_size: usize,
    fps: u32,
    rows: broadcast::Sender<Arc<Row>>,
    iq: broadcast::Sender<Arc<IqBlock>>,
    state: watch::Sender<RxState>,
    ctl: mpsc::Receiver<Ctl>,
    start_profile: usize,
    /// Volver al primer perfil cuando se van todos.
    reset: bool,
    chosen: Arc<AtomicUsize>,
    saved: Arc<StateFile>,
    history: Arc<History>,
}

fn show(s: &mut RxState, p: &Profile, profile: usize, background: bool) {
    (s.profile, s.background) = (profile, background);
    s.center_hz = p.center.0;
    s.sample_rate = p.sample_rate.0;
    (s.db_min, s.db_max) = p.waterfall_levels();
    s.waterfall_auto = p.waterfall_auto;
}

/// Quién decide el perfil.
struct Wanted {
    /// El que eligieron los oyentes.
    chosen: usize,
    /// El del segundo plano.
    background: Option<usize>,
    /// El de una tarea que no espera a que se vayan.
    reserved: Option<usize>,
}

impl Worker {
    /// Hay alguien conectado.
    fn people(&self) -> bool {
        self.rows.receiver_count() > 0
    }

    /// Deja todo como recién instalado: el primer perfil, en su frecuencia.
    fn forget(&self) {
        self.chosen.store(0, Ordering::Relaxed);
        self.saved.update(&self.cfg.id, |s| {
            *s = LastState {
                profile: 0,
                profile_name: self.cfg.profiles[0].name.clone(),
                tuning: None,
            }
        });
    }

    fn fail(&self, msg: rsdr_core::Text) {
        tracing::error!("receptor {}: {msg}", self.cfg.id);
        self.state.send_modify(|s| s.error = Some(msg));
    }

    /// Espera hasta `dur` atendiendo el control; devuelve `false` si hay que terminar.
    fn idle(&self, dur: Duration, wanted: &mut Wanted) -> bool {
        match self.ctl.recv_timeout(dur) {
            Ok(Ctl::SelectProfile(i)) => {
                wanted.chosen = i;
                true
            }
            Ok(Ctl::Background(b)) => {
                wanted.background = b;
                true
            }
            Ok(Ctl::Reserve(r)) => {
                wanted.reserved = r;
                true
            }
            Ok(Ctl::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => false,
            Err(mpsc::RecvTimeoutError::Timeout) => true,
        }
    }

    fn run(self) {
        let mut wanted = Wanted {
            chosen: self.start_profile,
            background: None,
            reserved: None,
        };
        // Si el dispositivo no abre (desenchufado, sin driver), se reintenta cada 5 s
        // y los oyentes ven el error en la interfaz.
        let opened = loop {
            match rsdr_device::open(&self.cfg.device, DeviceOptions::from(&self.cfg)) {
                Ok(o) => break o,
                Err(e) => {
                    self.fail(e.text());
                    if !self.idle(Duration::from_secs(5), &mut wanted) {
                        return;
                    }
                }
            }
        };
        let mut device = opened.device;
        if let Some(n) = &opened.notice {
            tracing::warn!("receptor {}: {n}", self.cfg.id);
        }
        self.state.send_modify(|s| s.notice = opened.notice.clone());

        let mut rows = Rows::new(self.fft_size, self.fps);
        let mut active = false;
        let mut profile = wanted.chosen;
        // De qué perfil es lo guardado para volver atrás.
        let mut stored = profile;
        // Cuándo se vio a la última persona.
        let mut last_seen: Option<Instant> = None;
        let started = Instant::now();
        // Alguien pudo dejarlo en otro perfil; también antes de reiniciar.
        let mut used = true;

        loop {
            loop {
                match self.ctl.try_recv() {
                    Ok(Ctl::SelectProfile(i)) => {
                        wanted.chosen = i;
                        active = false;
                    }
                    Ok(Ctl::Background(b)) => wanted.background = b,
                    Ok(Ctl::Reserve(r)) => wanted.reserved = r,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Ok(Ctl::Shutdown) | Err(mpsc::TryRecvError::Disconnected) => {
                        device.stop();
                        return;
                    }
                }
            }

            let people = self.people();
            if people {
                last_seen = Some(Instant::now());
                used = true;
            }
            let reserved = wanted.reserved;
            let background = wanted.background.filter(|_| {
                reserved.is_none() && !people && last_seen.is_none_or(|t| t.elapsed() >= GRACE)
            });

            if self.reset && used && !people && last_seen.unwrap_or(started).elapsed() >= GRACE {
                used = false;
                wanted.chosen = 0;
                self.forget();
                if background.is_none() && reserved.is_none() {
                    // Quien llegue ya lo ve en su lugar.
                    active &= profile == 0;
                    profile = 0;
                    self.state
                        .send_modify(|s| show(s, &self.cfg.profiles[0], 0, false));
                }
            }

            let busy = people || background.is_some() || reserved.is_some();
            // Sin oyentes ni segundo plano se libera el hardware.
            if !busy && self.iq.receiver_count() == 0 {
                if active {
                    device.stop();
                    active = false;
                }
                self.history.expire(now_ms());
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }

            // Si solo queda algún decodificador cerrándose, no se cambia nada.
            if busy {
                let target = reserved.or(background).unwrap_or(wanted.chosen);
                active &= target == profile;
                profile = target;
            }
            let p = &self.cfg.profiles[profile];
            // Se avisa antes de sintonizar: aunque falle, quien llega ya ve su perfil.
            let publish = |s: &mut RxState| {
                let before = (s.profile, s.background, s.reserved);
                show(s, p, profile, background.is_some());
                s.reserved = reserved.is_some();
                let changed = before != (s.profile, s.background, s.reserved);
                if changed {
                    s.error = None;
                }
                changed
            };
            if busy {
                self.state.send_if_modified(publish);
            }
            if !active {
                let configured = device
                    .set_gain(p.effective_gain(&self.cfg))
                    .and_then(|_| device.configure(p.center, p.sample_rate));
                if let Err(e) = configured {
                    self.fail(e.text());
                    device.stop();
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                let name = device.name();
                self.state.send_modify(|s| {
                    s.device = name;
                    s.error = None;
                });
                active = true;
                rows.restart();
                if stored != profile {
                    self.history.clear();
                    stored = profile;
                }
            }

            // Bloques de ~20 ms (y nunca menos que una FFT).
            let block_len = ((p.sample_rate.0 / 50) as usize).max(self.fft_size);
            let mut samples = vec![Complex32::default(); block_len];
            match device.read(&mut samples) {
                Ok(n) => samples.truncate(n),
                Err(e) => {
                    self.fail(e.text());
                    device.stop();
                    active = false;
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }

            self.history.push(&samples, p.sample_rate.0, now_ms());
            if people {
                rows.push(&samples, p.sample_rate.0, |row| {
                    let _ = self.rows.send(Arc::new(row));
                });
            }

            if self.iq.receiver_count() > 0 {
                let _ = self.iq.send(Arc::new(IqBlock {
                    sample_rate: p.sample_rate.0,
                    samples,
                }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn remembers_only_the_chosen_profile() {
        let dir = tempfile::tempdir().unwrap();
        let profile = |n| {
            format!("[[receiver.profile]]\nname = '{n}'\ncenter = '7 MHz'\nsample_rate = '1 MHz'\n")
        };
        let config = Config::from_toml_str(&format!(
            "[[receiver]]\nid = 'rtl'\ndevice = 'simulated'\n{}{}{}",
            profile("a"),
            profile("b"),
            profile("c"),
        ))
        .unwrap();
        let cfg = config.receivers[0].clone();
        let saved = Arc::new(StateFile::open(dir.path().join("state.json")));
        let rx = ReceiverHandle::start(cfg, &config, saved).unwrap();
        let tuning = |offset_hz| {
            let mode = ListenMode::analog(Mode::Lsb);
            let mut p = crate::listener::params_for(mode);
            p.offset_hz = offset_hz;
            Tuning::from_params(&p, mode)
        };
        assert!(rx.select_profile(1));
        rx.remember(1, tuning(-5_000.0));
        // Un pase de satélite puso otro perfil, y alguien sintoniza ahí.
        rx.remember(2, tuning(7_000.0));
        assert_eq!(rx.last_tuning(1), Some(tuning(-5_000.0)));
        rx.shutdown();
    }
}
