//! Radio digital con voz: lo común a todos los protocolos. Un hilo por oyente baja el canal del
//! IQ del receptor y se lo pasa al decodificador del protocolo, que entrega las llamadas; la voz
//! comprimida va a codecserver (ver [`super::codec`]). También sirve a POCSAG y FLEX, que solo traen mensajes.

use super::codec::{AMBE_3600, AMBE2_2450, AMBE2_3600, CODEC2_3200, Codec, IMBE_7200, Rate};
use super::fsk::Discriminator;
use super::{Context, DigitalMode};
use crate::dsp::DspOutput;
use crate::receiver::IqBlock;
use rsdr_core::protocol::{CallInfo, CellInfo, Decoded};
use rsdr_dsp::Complex32;
use rsdr_dsp::fir::{Decimator, smooth_decimation};
use rsdr_dsp::nco::Shifter;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Empezó, cambió o terminó una llamada.
    Call(CallInfo),
    /// Apareció la señal (con su código de color, si tiene) o se perdió.
    Signal { on: bool, color: Option<u16> },
    /// Hay señal, y se supo algo de la celda (TETRA).
    Cell { color: u16, cell: Box<CellInfo> },
    /// Un mensaje suelto.
    Message(Box<Decoded>),
    /// Voz comprimida de la llamada `call`: varias tramas de 20 ms.
    Voice {
        call: u64,
        slot: Option<u8>,
        rate: Rate,
        frames: Vec<u8>,
    },
}

/// Decodificador de un protocolo, a partir de la frecuencia instantánea en Hz.
pub trait Protocol: Send {
    fn push(&mut self, hz: &[f32], now: i64, out: &mut Vec<Event>);
    /// La señal misma, para los que necesitan la fase. Llega antes que su frecuencia.
    fn push_iq(&mut self, _iq: &[Complex32], _now: i64, _out: &mut Vec<Event>) {}
    /// Termina lo que estaba en curso.
    fn finish(&mut self, out: &mut Vec<Event>);
}

/// Arma un decodificador, con las muestras por segundo y la frecuencia sintonizada.
pub type Make = fn(f64, u64) -> Box<dyn Protocol>;

/// Una llamada que empieza.
pub fn new_call(mode: DigitalMode, kind: &str, freq: u64, now: i64) -> CallInfo {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    CallInfo {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        mode: mode.name().into(),
        kind: kind.into(),
        freq,
        start: now,
        ..Default::default()
    }
}

/// Cierra la llamada, si había una.
pub fn end_call(call: &mut Option<CallInfo>, now: i64, out: &mut Vec<Event>) {
    if let Some(mut call) = call.take() {
        call.end = Some(now.max(call.start));
        out.push(Event::Call(call));
    }
}

/// Lo que el hilo necesita saber del oyente.
#[derive(Clone, Copy, PartialEq)]
struct Wanted {
    /// Frecuencia sintonizada, respecto del centro del receptor.
    offset: f64,
    /// Quiere oír la voz, y de qué canal de tiempo (`None` = el que hable).
    voice: bool,
    slot: Option<u8>,
}

/// `None` para terminar.
type Shared = Mutex<Option<Wanted>>;

/// Decodifica en un hilo propio mientras exista.
pub struct VoiceDecoder {
    shared: Arc<Shared>,
    has_voice: bool,
}

impl VoiceDecoder {
    pub fn spawn(ctx: &Context, mode: DigitalMode, make: Make) -> Self {
        let shared = Arc::new(Mutex::new(Some(Wanted {
            offset: 0.0,
            voice: false,
            slot: None,
        })));
        let iq = ctx.rx.subscribe_iq();
        let state = ctx.rx.state();
        // El modo de voz más común de cada protocolo.
        let usual = match mode {
            DigitalMode::Ysf => AMBE2_2450,
            DigitalMode::Dstar => AMBE_3600,
            DigitalMode::P25 => IMBE_7200,
            DigitalMode::M17 => CODEC2_3200,
            _ => AMBE2_3600,
        };
        let codecserver = ctx.codecserver.clone().filter(|_| {
            !matches!(
                mode,
                DigitalMode::Pocsag | DigitalMode::Flex | DigitalMode::Tetra
            )
        });
        let has_voice = codecserver.is_some() || mode == DigitalMode::M17;
        let voice = VoiceOut::new(codecserver, usual, ctx.tx.clone());
        let (s, out) = (shared.clone(), ctx.tx.clone());
        let _ = std::thread::Builder::new()
            .name(format!("{}-{}", mode.name(), ctx.rx.id))
            .spawn(move || run(&s, (mode, make), iq, state, voice, out));
        Self { shared, has_voice }
    }

    fn change(&self, f: impl FnOnce(&mut Wanted)) {
        if let Some(w) = self.shared.lock().unwrap().as_mut() {
            f(w);
        }
    }
}

impl super::Decoder for VoiceDecoder {
    fn needs_audio(&self) -> bool {
        false
    }

    fn tuned(&mut self, offset_hz: f64) {
        self.change(|w| w.offset = offset_hz);
    }

    fn voice(&mut self, on: bool, slot: Option<u8>) {
        self.change(|w| (w.voice, w.slot) = (on, slot));
    }

    fn has_voice(&self) -> bool {
        self.has_voice
    }
}

impl Drop for VoiceDecoder {
    fn drop(&mut self) {
        *self.shared.lock().unwrap() = None;
    }
}

/// Elige qué llamada se oye y manda su voz a codecserver. Solo se conecta si alguien escucha,
/// porque un chip AMBE atiende a pocos a la vez.
struct VoiceOut {
    address: Option<String>,
    /// Modo del códec con el que se conecta antes de que hable alguien.
    usual: Rate,
    tx: mpsc::Sender<DspOutput>,
    codec: Option<(Rate, Codec)>,
    on: bool,
    slot: Option<u8>,
    /// Llamada que se está oyendo, y cuándo llegó lo último.
    playing: Option<(u64, Instant)>,
}

impl VoiceOut {
    /// Sin voz durante este tiempo, se puede pasar a la otra llamada.
    const HOLD: Duration = Duration::from_millis(500);

    fn new(address: Option<String>, usual: Rate, tx: mpsc::Sender<DspOutput>) -> Self {
        Self {
            address,
            usual,
            tx,
            codec: None,
            on: false,
            slot: None,
            playing: None,
        }
    }

    fn set(&mut self, on: bool, slot: Option<u8>) {
        if slot != self.slot {
            self.slot = slot;
            self.playing = None;
        }
        if on && !self.on {
            // Para que avise enseguida si no anda, y no recién cuando alguien habla.
            self.connect(self.usual);
        } else if !on {
            self.codec = None;
        }
        self.on = on;
    }

    fn connect(&mut self, rate: Rate) {
        if self.codec.as_ref().is_some_and(|c| c.0 == rate) {
            return;
        }
        let codec = match &self.address {
            _ if rate.name == CODEC2_3200.name => Codec::local(rate, self.tx.clone()),
            Some(address) => Codec::spawn(address.clone(), rate, self.tx.clone()),
            None => return,
        };
        self.codec = Some((rate, codec));
    }

    /// Si esta es la llamada que se oye.
    fn choose(&mut self, call: u64, slot: Option<u8>, now: Instant) -> bool {
        // En directo no hay canales de tiempo para elegir.
        if self.slot.is_some() && slot.is_some() && self.slot != slot {
            return false;
        }
        if self
            .playing
            .is_some_and(|(id, last)| id != call && now - last < Self::HOLD)
        {
            return false;
        }
        self.playing = Some((call, now));
        true
    }

    fn push(&mut self, call: u64, slot: Option<u8>, rate: Rate, frames: &[u8]) {
        if !self.on || !self.choose(call, slot, Instant::now()) {
            return;
        }
        self.connect(rate);
        if let Some((_, codec)) = &self.codec {
            for f in frames.chunks(rate.bytes) {
                codec.decode(f);
            }
        }
    }
}

struct Channel {
    /// Con qué se armó: centro, muestras por segundo y desplazamiento.
    setup: (u64, u64, f64),
    shifter: Shifter,
    decim: Decimator,
    disc: Discriminator,
    protocol: Box<dyn Protocol>,
}

impl Channel {
    fn new(setup: (u64, u64, f64), mode: DigitalMode, make: Make) -> Self {
        let width = match mode {
            DigitalMode::Dstar => 4_000.0,
            DigitalMode::Nxdn => 3_500.0,
            DigitalMode::Pocsag | DigitalMode::Flex => 8_000.0,
            _ => 6_000.0,
        };
        let protect = match mode {
            DigitalMode::Tetra => super::tetra::CUTOFF,
            _ => 9_000.0,
        };
        let (center, rate, offset) = setup;
        let rate = rate as f64;
        let total = smooth_decimation((rate / 48_000.0).floor() as usize);
        let low = rate / total as f64;
        Self {
            setup,
            shifter: Shifter::new(rate, -offset),
            decim: Decimator::new(rate, total, protect),
            disc: Discriminator::new(low, width),
            protocol: make(low, (center as f64 + offset).max(0.0) as u64),
        }
    }
}

fn run(
    shared: &Shared,
    (mode, make): (DigitalMode, Make),
    mut iq: tokio::sync::broadcast::Receiver<Arc<IqBlock>>,
    state: tokio::sync::watch::Receiver<crate::receiver::RxState>,
    mut voice: VoiceOut,
    out: mpsc::Sender<DspOutput>,
) {
    let mut channel: Option<Channel> = None;
    let (mut work, mut low, mut hz) = (Vec::new(), Vec::new(), Vec::new());
    let mut events = Vec::new();
    loop {
        let block = match iq.blocking_recv() {
            Ok(b) => Some(b),
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => None,
        };
        let wanted = *shared.lock().unwrap();
        if let Some(w) = wanted {
            voice.set(w.voice, w.slot);
        }
        let setup = block
            .as_ref()
            .zip(wanted)
            .map(|(b, w)| (state.borrow().center_hz, b.sample_rate, w.offset));
        // Otra frecuencia: lo que estaba en curso terminó.
        if channel.as_ref().map(|c| c.setup) != setup {
            if let Some(mut c) = channel.take() {
                c.protocol.finish(&mut events);
            }
            channel = setup.map(|s| Channel::new(s, mode, make));
        }
        if let (Some(c), Some(block)) = (&mut channel, &block) {
            work.clear();
            work.extend_from_slice(&block.samples);
            c.shifter.process_in_place(&mut work);
            low.clear();
            c.decim.process(&work, &mut low);
            let now = super::wsjt::now_ms();
            c.protocol.push_iq(&low, now, &mut events);
            c.disc.process(&mut low, &mut hz);
            c.protocol.push(&hz, now, &mut events);
        }
        for e in events.drain(..) {
            let e = match e {
                Event::Voice {
                    call,
                    slot,
                    rate,
                    frames,
                } => {
                    voice.push(call, slot, rate, &frames);
                    continue;
                }
                Event::Call(c) => DspOutput::Call(Box::new(c)),
                Event::Message(d) => DspOutput::Decoded(d),
                Event::Signal { on, color } => DspOutput::Signal {
                    mode,
                    on,
                    color,
                    cell: None,
                },
                Event::Cell { color, cell } => DspOutput::Signal {
                    mode,
                    on: true,
                    color: Some(color),
                    cell: Some(cell),
                },
            };
            if out.blocking_send(e).is_err() {
                return;
            }
        }
        if channel.is_none() {
            return;
        }
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;

    pub fn receive(p: &mut dyn Protocol, hz: &[f32]) -> Vec<Event> {
        let mut out = Vec::new();
        for (i, c) in hz.chunks(1000).enumerate() {
            p.push(c, i as i64 * 1000 * 1000 / 48_000, &mut out);
        }
        out
    }

    /// El último estado de cada llamada.
    pub fn calls(events: &[Event]) -> Vec<CallInfo> {
        let mut list: Vec<CallInfo> = Vec::new();
        for e in events {
            if let Event::Call(c) = e {
                match list.iter_mut().find(|x| x.id == c.id) {
                    Some(x) => *x = c.clone(),
                    None => list.push(c.clone()),
                }
            }
        }
        list
    }

    /// Voz comprimida de todas las llamadas.
    pub fn voice(events: &[Event]) -> Vec<u8> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Voice { frames, .. } => Some(frames.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_call_is_heard_at_a_time() {
        let (tx, _rx) = mpsc::channel(1);
        let mut v = VoiceOut::new(None, AMBE2_3600, tx);
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        assert!(v.choose(1, Some(1), at(0)));
        assert!(!v.choose(2, Some(2), at(30)), "sigue la primera");
        assert!(v.choose(1, Some(1), at(60)));
        assert!(v.choose(2, Some(2), at(700)), "la primera terminó");
        v.set(false, Some(1));
        assert!(!v.choose(2, Some(2), at(760)), "se eligió el otro canal");
        assert!(v.choose(3, Some(1), at(760)));
        assert!(v.choose(4, None, at(2000)), "en directo no hay canales");
    }
}
