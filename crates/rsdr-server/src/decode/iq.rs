//! Decodificadores que leen la banda entera del receptor (ADS-B, sensores, VDL2), en un hilo propio.

use super::{Context, DigitalMode};
use crate::dsp::DspOutput;
use num_complex::Complex32;
use rsdr_core::Text;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

/// Cuánto hay que quedarse en una frecuencia para empezar a escucharla.
const SETTLE: Duration = Duration::from_millis(300);

/// Qué está recibiendo el receptor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    pub center: u64,
    pub rate: u64,
    /// Frecuencia sintonizada por el oyente, respecto del centro.
    pub offset: f64,
}

pub trait IqMode: Send {
    fn process(&mut self, iq: &[Complex32], now: i64, out: &mut Vec<DspOutput>);
}

/// Arma el decodificador, o dice por qué no puede andar así.
pub type Make = Box<dyn Fn(Tuning) -> Result<Box<dyn IqMode>, Text> + Send>;

pub struct IqDecoder {
    stop: Arc<AtomicBool>,
    offset: Option<Arc<std::sync::Mutex<f64>>>,
}

impl IqDecoder {
    /// `follows`: escucha donde está sintonizado el oyente, y no toda la banda.
    pub fn spawn(ctx: &Context, mode: DigitalMode, follows: bool, make: Make) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let offset = Arc::new(std::sync::Mutex::new(0.0));
        let (s, o, tx) = (stop.clone(), offset.clone(), ctx.tx.clone());
        let mut iq = ctx.rx.subscribe_iq();
        let state = ctx.rx.state();
        let _ = std::thread::Builder::new()
            .name(format!("{}-{}", mode.name(), ctx.rx.id))
            .spawn(move || {
                let mut setup = None;
                let mut wait: Option<(Tuning, Instant)> = None;
                let mut decoder: Option<Box<dyn IqMode>> = None;
                let mut had_problem = false;
                let mut out = Vec::new();
                while !s.load(Ordering::Acquire) {
                    let block = match iq.blocking_recv() {
                        Ok(b) => b,
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => return,
                    };
                    let tuning = Tuning {
                        center: state.borrow().center_hz,
                        rate: block.sample_rate,
                        offset: *o.lock().expect("lock"),
                    };
                    // Al girar el dial se espera a que se quede quieto.
                    if setup.is_some() && setup != Some(tuning) {
                        match wait {
                            Some((t, since)) if t == tuning => {
                                if since.elapsed() < SETTLE {
                                    continue;
                                }
                            }
                            _ => {
                                wait = Some((tuning, Instant::now()));
                                continue;
                            }
                        }
                    }
                    if setup != Some(tuning) {
                        // Primero se cierra el anterior (puede ser un programa aparte).
                        drop(decoder.take());
                        setup = Some(tuning);
                        let made = make(tuning);
                        if made.is_err() || had_problem {
                            had_problem = made.is_err();
                            out.push(DspOutput::VoiceProblem(made.as_ref().err().cloned()));
                        }
                        decoder = made.ok();
                    }
                    if let Some(d) = &mut decoder {
                        d.process(&block.samples, super::wsjt::now_ms(), &mut out);
                    }
                    for e in out.drain(..) {
                        if tx.blocking_send(e).is_err() {
                            return;
                        }
                    }
                }
            });
        Self {
            stop,
            offset: follows.then_some(offset),
        }
    }
}

impl super::Decoder for IqDecoder {
    fn needs_audio(&self) -> bool {
        false
    }

    fn tuned(&mut self, offset_hz: f64) {
        if let Some(o) = &self.offset {
            *o.lock().expect("lock") = offset_hz;
        }
    }
}

impl Drop for IqDecoder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
