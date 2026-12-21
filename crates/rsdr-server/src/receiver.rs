//! Un hilo por receptor: lee IQ del dispositivo, calcula la cascada una sola vez y
//! reparte tanto las filas de cascada como los bloques IQ (para la demodulación de cada oyente).

use crate::decode::ListenMode;
use crate::persist::{StateFile, Tuning};
use num_complex::Complex32;
use rsdr_core::config::{Profile, ReceiverConfig, ServerConfig};
use rsdr_core::protocol::{ProfileInfo, ReceiverInfo};
use rsdr_device::DeviceOptions;
use rsdr_dsp::{DemodParams, Mode, WaterfallFft};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::sync::{broadcast, watch};

/// Máximo de FFT promediadas por fila; el resto de las muestras no se usa para la cascada.
const MAX_FFTS_PER_ROW: u32 = 16;

/// Una fila de cascada en dBFS.
pub struct Row {
    pub seq: u32,
    pub db: Vec<f32>,
}

/// Un bloque de muestras IQ (unos 20 ms) para los demoduladores.
pub struct IqBlock {
    pub sample_rate: u64,
    pub samples: Vec<Complex32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RxState {
    pub profile: usize,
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
    thread: Mutex<Option<JoinHandle<()>>>,
    saved: Arc<StateFile>,
}

impl ReceiverHandle {
    pub fn start(
        cfg: ReceiverConfig,
        server: &ServerConfig,
        saved: Arc<StateFile>,
    ) -> anyhow::Result<Arc<Self>> {
        let (rows, _) = broadcast::channel(8);
        let (iq, _) = broadcast::channel(16);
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
            thread: Mutex::new(None),
            saved,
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

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Row>> {
        self.rows.subscribe()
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
        if self.state.borrow().profile != index {
            self.saved.update(&self.id, |s| {
                s.profile = index;
                s.profile_name = p.name.clone();
                s.tuning = None;
            });
        }
        true
    }

    /// Guarda la sintonía de quien acaba de usar el receptor.
    pub fn remember(&self, profile: usize, params: &DemodParams, mode: ListenMode) {
        let name = self
            .profiles
            .get(profile)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        self.saved.update(&self.id, |s| {
            s.profile = profile;
            s.profile_name = name;
            s.tuning = Some(Tuning::from_params(params, mode));
        });
    }

    /// La última sintonía guardada para ese perfil, si la hay.
    pub fn last_tuning(&self, profile: usize) -> Option<(DemodParams, ListenMode)> {
        let s = self.saved.get(&self.id)?;
        let name = &self.profiles.get(profile)?.name;
        if s.profile != profile || &s.profile_name != name {
            return None;
        }
        s.tuning?.to_params()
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
}

impl Worker {
    fn listeners(&self) -> usize {
        self.rows.receiver_count() + self.iq.receiver_count()
    }

    fn fail(&self, msg: rsdr_core::Text) {
        tracing::error!("receptor {}: {msg}", self.cfg.id);
        self.state.send_modify(|s| s.error = Some(msg));
    }

    /// Espera hasta `dur` atendiendo el control; devuelve `false` si hay que terminar.
    fn idle(&self, dur: Duration, profile: &mut usize) -> bool {
        match self.ctl.recv_timeout(dur) {
            Ok(Ctl::SelectProfile(i)) => {
                *profile = i;
                true
            }
            Ok(Ctl::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => false,
            Err(mpsc::RecvTimeoutError::Timeout) => true,
        }
    }

    fn run(self) {
        let mut profile = self.start_profile;
        // Si el dispositivo no abre (desenchufado, sin driver), se reintenta cada 5 s
        // y los oyentes ven el error en la interfaz.
        let opened = loop {
            match rsdr_device::open(&self.cfg.device, DeviceOptions::from(&self.cfg)) {
                Ok(o) => break o,
                Err(e) => {
                    self.fail(e.text());
                    if !self.idle(Duration::from_secs(5), &mut profile) {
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

        let mut fft = WaterfallFft::new(self.fft_size);
        let mut seq = 0u32;
        let mut active = false;
        let mut since_row = 0u64;

        loop {
            loop {
                match self.ctl.try_recv() {
                    Ok(Ctl::SelectProfile(i)) => {
                        profile = i;
                        active = false;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Ok(Ctl::Shutdown) | Err(mpsc::TryRecvError::Disconnected) => {
                        device.stop();
                        return;
                    }
                }
            }

            // Sin oyentes se libera el hardware.
            if self.listeners() == 0 {
                if active {
                    device.stop();
                    active = false;
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }

            let p = &self.cfg.profiles[profile];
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
                    s.profile = profile;
                    s.center_hz = p.center.0;
                    s.sample_rate = p.sample_rate.0;
                    (s.db_min, s.db_max) = p.waterfall_levels();
                    s.waterfall_auto = p.waterfall_auto;
                    s.device = name;
                    s.error = None;
                });
                active = true;
                since_row = 0;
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

            // Cascada: hasta MAX_FFTS_PER_ROW FFT por fila, una fila cada 1/fps segundos.
            let per_row = (p.sample_rate.0 / self.fps as u64).max(self.fft_size as u64);
            for chunk in samples.chunks_exact(self.fft_size) {
                if fft.pending() < MAX_FFTS_PER_ROW {
                    fft.push(chunk);
                }
                since_row += self.fft_size as u64;
                if since_row >= per_row {
                    since_row -= per_row;
                    if let Some(db) = fft.take_row() {
                        seq = seq.wrapping_add(1);
                        let _ = self.rows.send(Arc::new(Row { seq, db }));
                    }
                }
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
