//! Demodulación de un oyente en su propio hilo: recibe bloques IQ del receptor y
//! devuelve audio en tramas de 20 ms, más el nivel de señal para el S-meter.

use crate::receiver::ReceiverHandle;
use rsdr_core::protocol::RdsInfo;
use rsdr_dsp::rds::Station;
use rsdr_dsp::{DemodChain, DemodParams, Mode, Rds};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

pub enum DspOutput {
    /// Audio PCM de 16 bits a `rate` muestras/s.
    Audio { rate: u32, pcm: Vec<i16> },
    /// Nivel en dBFS.
    Level(f32),
    /// La reducción de ruido automática cambió de nivel (dB).
    NoiseReduction(f32),
    /// Cambiaron los datos de la FM comercial; `None` si dejó de haber.
    Rds(Option<RdsInfo>),
    /// Mensaje del decodificador digital.
    Decoded(Box<rsdr_core::protocol::Decoded>),
    /// Texto corrido de un modo como RTTY.
    Text {
        mode: crate::decode::DigitalMode,
        text: String,
    },
    /// Una llamada de radio digital empezó, cambió o terminó.
    Call(Box<rsdr_core::protocol::CallInfo>),
    /// Apareció o se perdió una señal de radio digital, con su código de color si tiene.
    Signal {
        mode: crate::decode::DigitalMode,
        on: bool,
        color: Option<u16>,
        cell: Option<Box<rsdr_core::protocol::CellInfo>>,
    },
    /// Voz digital decodificada, a 12 kHz.
    Voice(Vec<i16>),
    /// Por qué no se puede decodificar la voz; `None` si anda.
    VoiceProblem(Option<rsdr_core::Text>),
    /// Empieza una imagen (SSTV).
    ImageStart {
        mode: crate::decode::DigitalMode,
        id: u16,
        format: &'static str,
        width: usize,
        height: usize,
    },
    /// Renglones desde `y`, en RGB.
    ImageRows { id: u16, y: u16, rgb: Vec<u8> },
    /// Terminó la imagen; con su ficha si se guardó.
    ImageEnd {
        mode: crate::decode::DigitalMode,
        id: u16,
        image: Option<rsdr_core::protocol::ImageInfo>,
    },
}

struct Shared {
    params: Mutex<DemodParams>,
    generation: AtomicU64,
    stop: AtomicBool,
}

/// Mientras exista, el hilo de demodulación sigue corriendo.
pub struct ClientDsp {
    shared: Arc<Shared>,
}

impl ClientDsp {
    pub fn spawn(rx: &ReceiverHandle, params: DemodParams, out: mpsc::Sender<DspOutput>) -> Self {
        let shared = Arc::new(Shared {
            params: Mutex::new(params),
            generation: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        });
        let iq = rx.subscribe_iq();
        let sample_rate = rx.state().borrow().sample_rate;
        let s = shared.clone();
        let _ = std::thread::Builder::new()
            .name(format!("dsp-{}", rx.id))
            .spawn(move || run(s, iq, sample_rate, out));
        Self { shared }
    }

    pub fn update(&self, params: DemodParams) {
        *self.shared.params.lock().expect("lock") = params;
        self.shared.generation.fetch_add(1, Ordering::Release);
    }
}

impl Drop for ClientDsp {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}

/// RDS de la FM que se escucha: arranca solo en WFM, y de cero al cambiar de radio.
#[derive(Default)]
struct RdsTap {
    decoder: Option<Rds>,
    offset_hz: f64,
    /// Lo último que le llegó al oyente.
    sent: Option<Station>,
}

impl RdsTap {
    /// Más que esto es otra radio; menos, un ajuste fino.
    const RETUNE_HZ: f64 = 40_000.0;

    fn process(&mut self, chain: &DemodChain, out: &mpsc::Sender<DspOutput>) {
        let p = chain.params();
        if p.mode != Mode::Wfm || (p.offset_hz - self.offset_hz).abs() > Self::RETUNE_HZ {
            self.decoder = None;
        }
        if p.mode == Mode::Wfm {
            let decoder = self.decoder.get_or_insert_with(|| {
                self.offset_hz = p.offset_hz;
                Rds::new(chain.if_rate())
            });
            decoder.process(chain.mpx());
        }
        let now = self.decoder.as_ref().and_then(Rds::station);
        // Si no hay lugar en la cola, se prueba de nuevo en el próximo bloque.
        if now != self.sent.as_ref() && out.try_send(DspOutput::Rds(now.map(info))).is_ok() {
            self.sent = now.cloned();
        }
    }
}

fn info(s: &Station) -> RdsInfo {
    RdsInfo {
        pi: format!("{:04X}", s.pi),
        name: s.name.clone(),
        text: s.text.clone(),
        program: s.program,
        traffic: s.traffic,
        announcement: s.announcement,
    }
}

fn run(
    shared: Arc<Shared>,
    mut iq: tokio::sync::broadcast::Receiver<Arc<crate::receiver::IqBlock>>,
    mut rate: u64,
    out: mpsc::Sender<DspOutput>,
) {
    let mut seen = shared.generation.load(Ordering::Acquire);
    let mut chain = DemodChain::new(rate as f64, shared.params.lock().expect("lock").clone());
    let mut audio: Vec<f32> = Vec::new();
    let mut blocks = 0u32;
    // Lo último que se avisó de la reducción de ruido automática.
    let mut reduction = None;
    let mut rds = RdsTap::default();

    while !shared.stop.load(Ordering::Acquire) {
        let block = match iq.blocking_recv() {
            Ok(b) => b,
            // Si este hilo se atrasa, se saltean bloques (un corte breve) en vez de acumular retraso.
            Err(RecvError::Lagged(n)) => {
                tracing::debug!("demodulador atrasado: se saltearon {n} bloques");
                continue;
            }
            Err(RecvError::Closed) => return,
        };
        let generation = shared.generation.load(Ordering::Acquire);
        if block.sample_rate != rate {
            rate = block.sample_rate;
            chain = DemodChain::new(rate as f64, shared.params.lock().expect("lock").clone());
            seen = generation;
            audio.clear();
            rds.decoder = None;
        } else if generation != seen {
            let before = chain.audio_rate();
            chain.update(shared.params.lock().expect("lock").clone());
            seen = generation;
            if chain.audio_rate() != before {
                audio.clear();
            }
        }

        chain.process(&block.samples, &mut audio);
        rds.process(&chain, &out);
        let audio_rate = chain.audio_rate();
        let frame = (audio_rate / 50) as usize;
        let mut start = 0;
        while audio.len() - start >= frame {
            let pcm = audio[start..start + frame]
                .iter()
                .map(|x| (x * 32767.0) as i16)
                .collect();
            start += frame;
            // Si la conexión no da abasto se descarta audio: mejor un corte que retraso creciente.
            if out
                .try_send(DspOutput::Audio {
                    rate: audio_rate,
                    pcm,
                })
                .is_err()
                && out.is_closed()
            {
                return;
            }
        }
        audio.drain(..start);

        blocks += 1;
        if blocks.is_multiple_of(5) {
            let _ = out.try_send(DspOutput::Level(chain.level_db()));
            let now = chain.auto_reduction_db().map(f32::round);
            if now != reduction {
                reduction = now;
                if let Some(db) = now {
                    let _ = out.try_send(DspOutput::NoiseReduction(db));
                }
            }
        }
    }
}
