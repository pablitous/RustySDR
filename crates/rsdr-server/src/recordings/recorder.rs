//! Graba una frecuencia de un receptor mientras dure la tarea.

use super::file::Take;
use super::{Label, Store};
use crate::ReceiverHandle;
use crate::decode::ListenMode;
use crate::decode::wsjt::now_ms;
use crate::dsp::{ClientDsp, DspOutput};
use crate::listener::{AutoSquelch, params_for};
use crate::satellites::Track;
use rsdr_dsp::WaterfallFft;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, oneshot};

/// Las grabaciones largas se parten: así se pueden escuchar y borrar de a una.
const LONGEST_S: usize = 3600;
/// Silencio que separa dos conversaciones.
const HANG_S: usize = 5;
/// Lo que se guarda de ese silencio.
const TAIL_MS: usize = 300;
/// Audio anterior a la señal: el nivel llega un poco después que el sonido.
const LEAD_MS: usize = 200;
/// Menos señal que esto es un ruido.
const SHORTEST_MS: usize = 500;
/// Si no se pudo escribir (disco lleno), cuánto se espera para probar otra vez.
const RETRY_S: usize = 60;
/// Cada cuánto se mide el ruido, y promediando cuántas transformadas.
const NOISE_EVERY: Duration = Duration::from_millis(250);
const NOISE_FFTS: u32 = 8;
/// Cada cuánto se corrige la frecuencia de un satélite. En lo peor del pase cambia unos 100 Hz por segundo.
pub const FOLLOW: Duration = Duration::from_secs(2);

/// Mientras exista, sigue grabando.
pub struct Recorder {
    _stop: oneshot::Sender<()>,
    writing: Arc<AtomicBool>,
}

impl Recorder {
    pub fn start(
        rx: &Arc<ReceiverHandle>,
        store: &Arc<Store>,
        label: Label,
        mode: ListenMode,
        on_signal: bool,
        track: Option<Track>,
    ) -> Self {
        let (stop, stopped) = oneshot::channel();
        let writing = Arc::new(AtomicBool::new(false));
        let capture = Capture::new(store.clone(), label, on_signal, writing.clone());
        tokio::spawn(run(rx.clone(), capture, mode, track, stopped));
        Self {
            _stop: stop,
            writing,
        }
    }

    /// Si está escribiendo un archivo, o esperando que haya señal.
    pub fn writing(&self) -> Arc<AtomicBool> {
        self.writing.clone()
    }
}

async fn run(
    rx: Arc<ReceiverHandle>,
    mut capture: Capture,
    mode: ListenMode,
    track: Option<Track>,
    mut stopped: oneshot::Receiver<()>,
) {
    let center = rx.state().borrow().center_hz as f64;
    let mut params = params_for(mode);
    let offset = capture.label.freq as f64 - center;
    let shift = || track.as_ref().map_or(0.0, Track::shift);
    params.offset_hz = offset + shift();
    let mut follow = tokio::time::interval(FOLLOW);
    let (tx, mut out) = mpsc::channel(64);
    let dsp = ClientDsp::spawn(&rx, params.clone(), tx);
    let mut iq = rx.subscribe_iq();
    let mut fft = WaterfallFft::new(rx.fft_size);
    drop(rx);
    let mut squelch = AutoSquelch::default();
    let mut measured = Instant::now();
    loop {
        tokio::select! {
            biased;
            _ = &mut stopped => return,
            o = out.recv() => match o {
                Some(DspOutput::Audio { rate, pcm }) => capture.audio(rate as usize, &pcm, now_ms()),
                Some(DspOutput::Level(db)) => capture.level(db, params.squelch_db),
                Some(_) => {}
                None => return,
            },
            _ = follow.tick(), if track.is_some() => {
                params.offset_hz = offset + shift();
                dsp.update(params.clone());
            }
            block = iq.recv(), if capture.on_signal => match block {
                Ok(b) => {
                    if fft.pending() == 0 && measured.elapsed() < NOISE_EVERY && params.squelch_db.is_some() {
                        continue;
                    }
                    for chunk in b.samples.chunks_exact(fft.size()) {
                        fft.push(chunk);
                    }
                    if fft.pending() >= NOISE_FFTS
                        && let Some(row) = fft.take_row()
                    {
                        measured = Instant::now();
                        if let Some(db) = squelch.step(&row, b.sample_rate as f64, &params) {
                            params.squelch_db = Some(db);
                            dsp.update(params.clone());
                        }
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
        }
    }
}

/// Decide cuándo empieza y termina cada archivo.
struct Capture {
    store: Arc<Store>,
    label: Label,
    on_signal: bool,
    writing: Arc<AtomicBool>,
    take: Option<Take>,
    rate: usize,
    open: bool,
    /// Antes de la señal, lo último que se oyó; en el medio, el silencio que quizás no se guarde.
    waiting: Vec<i16>,
    /// Muestras con señal del archivo en curso.
    signal: usize,
    /// Muestras hasta volver a probar, después de un error.
    pause: usize,
}

impl Capture {
    fn new(store: Arc<Store>, label: Label, on_signal: bool, writing: Arc<AtomicBool>) -> Self {
        Self {
            store,
            label,
            on_signal,
            writing,
            take: None,
            rate: 0,
            open: false,
            waiting: Vec::new(),
            signal: 0,
            pause: 0,
        }
    }

    /// Nivel de la señal contra el del ruido, con la misma histéresis que el squelch.
    fn level(&mut self, db: f32, squelch: Option<f32>) {
        self.open = squelch.is_some_and(|th| db > if self.open { th - 3.0 } else { th });
    }

    fn audio(&mut self, rate: usize, pcm: &[i16], now: i64) {
        if rate != self.rate {
            self.end();
            self.waiting.clear();
            self.rate = rate;
        }
        if self.pause > 0 {
            self.pause = self.pause.saturating_sub(pcm.len());
            return;
        }
        if self.on_signal && !self.open {
            self.waiting.extend_from_slice(pcm);
            if self.take.is_none() {
                let lead = rate * LEAD_MS / 1000;
                let extra = self.waiting.len().saturating_sub(lead);
                self.waiting.drain(..extra);
            } else if self.waiting.len() >= rate * HANG_S {
                self.end();
            }
            return;
        }
        if let Err(e) = self.write(pcm, now) {
            tracing::warn!("no se pudo grabar {:?}: {e}", self.label.name);
            self.pause = rate * RETRY_S;
            self.waiting.clear();
            self.take = None;
            self.writing.store(false, Ordering::Relaxed);
        }
    }

    fn write(&mut self, pcm: &[i16], now: i64) -> std::io::Result<()> {
        let take = match &mut self.take {
            Some(t) => t,
            None => {
                let before = (self.waiting.len() * 1000 / self.rate) as i64;
                self.signal = 0;
                self.writing.store(true, Ordering::Relaxed);
                self.take.insert(Take::start(
                    &self.store,
                    &self.label,
                    now - before,
                    self.rate as u32,
                )?)
            }
        };
        take.push(&self.waiting)?;
        self.waiting.clear();
        take.push(pcm)?;
        self.signal += pcm.len();
        if take.seconds() >= LONGEST_S as f64 {
            self.end();
        }
        Ok(())
    }

    fn end(&mut self) {
        self.writing.store(false, Ordering::Relaxed);
        let Some(mut take) = self.take.take() else {
            return;
        };
        if self.on_signal && self.signal < self.rate * SHORTEST_MS / 1000 {
            take.discard();
        } else {
            let tail = self.waiting.len().min(self.rate * TAIL_MS / 1000);
            let _ = take.push(&self.waiting[..tail]);
            take.finish();
        }
        self.waiting.clear();
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsdr_core::config::RecordingsConfig;

    const RATE: usize = 12_000;

    /// En WAV: comprimir una hora de audio tarda demasiado.
    fn capture(on_signal: bool) -> (tempfile::TempDir, Arc<Store>, Capture) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(
            dir.path().join("recordings"),
            &RecordingsConfig {
                format: rsdr_core::config::RecordingFormat::Wav,
                ..Default::default()
            },
        ));
        let label = Label {
            freq: 121_500_000,
            mode: "am",
            name: "x".into(),
        };
        let c = Capture::new(store.clone(), label, on_signal, Default::default());
        (dir, store, c)
    }

    /// Pasa `ms` de audio con ese nivel; el tiempo avanza con él.
    fn feed(c: &mut Capture, now: &mut i64, ms: usize, db: f32) {
        for _ in 0..ms / 20 {
            c.level(db, Some(-80.0));
            c.audio(RATE, &[100; RATE / 50], *now);
            *now += 20;
        }
    }

    #[test]
    fn one_file_per_conversation() {
        let (_dir, store, mut c) = capture(true);
        let mut now = 1_000_000_000_000;
        feed(&mut c, &mut now, 10_000, -90.0);
        let start = now;
        // Una charla con pausas, un ruido suelto y otra charla.
        feed(&mut c, &mut now, 3000, -50.0);
        feed(&mut c, &mut now, 4000, -90.0);
        feed(&mut c, &mut now, 2000, -50.0);
        assert!(c.writing.load(Ordering::Relaxed));
        feed(&mut c, &mut now, 20_000, -90.0);
        assert!(!c.writing.load(Ordering::Relaxed));
        feed(&mut c, &mut now, 100, -50.0);
        feed(&mut c, &mut now, 20_000, -90.0);
        feed(&mut c, &mut now, 1000, -50.0);
        drop(c);
        let list = store.list();
        let seconds: Vec<f64> = list.iter().rev().map(|r| r.seconds).collect();
        // Cada una con su comienzo (0,2 s) y, si terminó, un poco de silencio (0,3 s).
        assert_eq!(seconds, [9.5, 1.2]);
        assert_eq!(list[1].time, (start - 200) / 1000 * 1000);
    }

    #[test]
    fn the_whole_time_is_split_by_the_hour() {
        let (_dir, store, mut c) = capture(false);
        for i in 0..3 {
            c.audio(
                RATE,
                &vec![0; RATE * 1800],
                1_000_000_000_000 + i * 1_800_000,
            );
        }
        drop(c);
        let seconds: Vec<f64> = store.list().iter().map(|r| r.seconds).collect();
        assert_eq!(seconds, [1800.0, 3600.0]);
    }

    #[test]
    fn a_signal_near_the_edge_does_not_flap() {
        let (_dir, _store, mut c) = capture(true);
        for (db, open) in [(-81.0, false), (-79.0, true), (-82.0, true), (-84.0, false)] {
            c.level(db, Some(-80.0));
            assert_eq!(c.open, open, "{db}");
        }
        // Hasta medir el ruido no se sabe.
        c.level(0.0, None);
        assert!(!c.open);
    }
}
