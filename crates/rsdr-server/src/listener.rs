//! Estado de un oyente, común a los dos protocolos: receptor elegido, demodulación, audio y
//! decodificación de modos digitales.

use crate::aircraft::AircraftList;
use crate::decode::images::ImageStore;
use crate::decode::wsjt::{self, Tools};
use crate::decode::{Context, Decoder, DigitalMode, ListenMode};
use crate::dsp::{ClientDsp, DspOutput};
use crate::persist::Tuning;
use crate::{Live, ReceiverHandle};
use rsdr_core::Text;
use rsdr_core::protocol::ServerMessage;
use rsdr_dsp::{DemodParams, Mode, Reduction};
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Squelch automático: sigue al ruido de fondo.
#[derive(Default)]
pub(crate) struct AutoSquelch {
    /// Ruido del canal en dBFS; `None` hasta medirlo en la frecuencia actual.
    noise: Option<f32>,
    /// Filas de la cascada desde la última medición.
    rows: u32,
}

impl AutoSquelch {
    /// Cuánto por encima del ruido se abre (dB).
    const MARGIN: f32 = 6.0;

    /// Mide con una fila de la cascada. Devuelve el nivel de squelch, si cambió.
    pub(crate) fn step(&mut self, row: &[f32], rate: f64, p: &DemodParams) -> Option<f32> {
        let now = rsdr_dsp::channel_noise(row, rate, p.offset_hz, p.low_cut, p.high_cut);
        let (noise, fresh) = match self.noise {
            Some(n) => (n + (now - n) * 0.2, false),
            None => (now, true),
        };
        self.noise = Some(noise);
        let db = (noise + Self::MARGIN).clamp(-150.0, 0.0).round();
        // Un cambio de menos de 1 dB puede ser solo el redondeo.
        let near = |old: f32| (noise + Self::MARGIN - old).abs() < 1.0;
        let same = p.squelch_db == Some(db) || (!fresh && p.squelch_db.is_some_and(near));
        (!same).then_some(db)
    }
}

pub struct Listener {
    pub rx: Arc<ReceiverHandle>,
    pub params: DemodParams,
    /// Modo pedido (los digitales usan `params.mode` como modo de base).
    pub mode: ListenMode,
    auto_squelch: Option<AutoSquelch>,
    /// Reducción de ruido en dB. Es de cada oyente: no depende del perfil ni del modo.
    noise_reduction: Option<Reduction>,
    dsp: Option<ClientDsp>,
    /// El oyente pidió escuchar el audio.
    want_audio: bool,
    tx: mpsc::Sender<DspOutput>,
    /// Último perfil visto, para reiniciar la sintonía al cambiarlo.
    profile: Option<usize>,
    tools: Arc<Tools>,
    images: Arc<ImageStore>,
    aircraft: Arc<AircraftList>,
    codecserver: Option<String>,
    voice: VoiceBuffer,
    voice_slot: Option<u8>,
    voice_problem: Option<Text>,
    /// Modo para el que se armó `decoder`.
    decoder_mode: Option<DigitalMode>,
    /// `None` en los modos analógicos, o si falta el programa que decodifica.
    decoder: Option<Box<dyn Decoder>>,
}

impl Listener {
    pub fn new(rx: Arc<ReceiverHandle>, live: &Live) -> (Self, mpsc::Receiver<DspOutput>) {
        let (tx, out) = mpsc::channel(64);
        let mode = rx.profile_mode(0);
        let params = params_for(mode);
        (
            Self {
                rx,
                params,
                mode,
                auto_squelch: None,
                noise_reduction: None,
                dsp: None,
                want_audio: false,
                tx,
                profile: None,
                tools: live.tools.clone(),
                images: live.images.clone(),
                aircraft: live.aircraft.clone(),
                codecserver: live
                    .config
                    .decoders
                    .codecserver
                    .as_ref()
                    .map(|c| c.trim().to_string())
                    .filter(|c| !c.is_empty()),
                voice: VoiceBuffer::default(),
                voice_slot: None,
                voice_problem: None,
                decoder_mode: None,
                decoder: None,
            },
            out,
        )
    }

    /// Si hay que mandarle audio al oyente.
    pub fn audio_enabled(&self) -> bool {
        self.want_audio
    }

    pub fn set_audio(&mut self, on: bool) {
        self.want_audio = on;
        self.update_dsp();
    }

    /// Si el modo elegido decodifica el audio (y no el IQ).
    pub fn decodes_audio(&self) -> bool {
        self.decoder.as_ref().is_some_and(|d| d.needs_audio())
    }

    /// El perfil en el que está sintonizado.
    pub fn profile(&self) -> Option<usize> {
        self.profile
    }

    pub fn digital(&self) -> Option<DigitalMode> {
        self.mode.digital
    }

    /// La demodulación corre si alguien escucha o si hay que decodificar.
    fn update_dsp(&mut self) {
        if self.decoder_mode != self.mode.digital {
            self.decoder_mode = self.mode.digital;
            self.voice = VoiceBuffer::default();
            self.voice_problem = None;
            let ctx = Context {
                rx: self.rx.clone(),
                tools: self.tools.clone(),
                images: self.images.clone(),
                aircraft: self.aircraft.clone(),
                codecserver: self.codecserver.clone(),
                tx: self.tx.clone(),
            };
            self.decoder = self.mode.digital.and_then(|d| d.start(&ctx));
        }
        if let Some(d) = &mut self.decoder {
            d.tuned(self.params.offset_hz);
            d.voice(self.want_audio, self.voice_slot);
        }
        let need = self.want_audio || self.decoder.as_ref().is_some_and(|d| d.needs_audio());
        match (need, self.dsp.is_some()) {
            (true, false) => {
                self.dsp = Some(ClientDsp::spawn(
                    &self.rx,
                    self.dsp_params(),
                    self.tx.clone(),
                ))
            }
            (false, true) => self.dsp = None,
            _ => {}
        }
    }

    /// Lo que se estaba decodificando era de otra frecuencia.
    fn retune_decoder(&mut self) {
        if let Some(d) = &mut self.decoder {
            d.retune();
        }
    }

    /// Cambia de receptor (vuelve a arrancar la demodulación si estaba encendida).
    pub fn switch_receiver(&mut self, rx: Arc<ReceiverHandle>) {
        self.dsp = None;
        self.decoder = None;
        self.decoder_mode = None;
        self.rx = rx;
        self.profile = None;
        self.update_dsp();
    }

    /// Pasa a oír el mismo receptor en otro momento, o en vivo: no cambia la sintonía.
    pub fn switch_moment(&mut self, rx: Arc<ReceiverHandle>) {
        self.dsp = None;
        self.decoder = None;
        self.decoder_mode = None;
        self.rx = rx;
        self.push();
    }

    /// Llamar cuando cambia el estado del receptor. Devuelve `true` si cambió de perfil
    /// (en ese caso la sintonía vuelve al centro con el modo del perfil).
    pub fn on_receiver_state(&mut self, profile: usize) -> bool {
        if self.profile == Some(profile) {
            return false;
        }
        let first = self.profile.is_none();
        self.profile = Some(profile);
        // Un cambio de perfil cambia la frecuencia: el ciclo en curso no sirve.
        self.retune_decoder();
        // Al conectarse, se retoma la sintonía de la última persona que usó este perfil.
        if first
            && let Some(last) = self.rx.last_tuning(profile)
            && let Some((p, mode)) = last.to_params()
        {
            self.auto_squelch = last.squelch_auto.then(AutoSquelch::default);
            self.params = p;
            self.mode = mode;
        } else {
            let fixed = self.rx.profile_squelch(profile);
            // El nivel que pide el perfil manda.
            self.auto_squelch =
                (self.auto_squelch.is_some() && fixed.is_none()).then(AutoSquelch::default);
            let squelch = fixed.or(self.params.squelch_db);
            self.mode = self.rx.profile_mode(profile);
            self.params = params_for(self.mode);
            self.params.offset_hz = self.rx.profile_start_offset(profile);
            self.params.squelch_db = squelch;
        }
        self.push();
        true
    }

    pub fn tune(
        &mut self,
        offset_hz: f64,
        mode: ListenMode,
        low_cut: Option<i32>,
        high_cut: Option<i32>,
    ) {
        let half = self.rx.state().borrow().sample_rate as f64 / 2.0;
        let (dl, dh) = mode.passband();
        let mode_changed = mode != self.mode;
        if mode_changed || (offset_hz - self.params.offset_hz).abs() > 1.0 {
            // El ciclo grabado hasta ahora era de otra frecuencia.
            self.retune_decoder();
        }
        self.params.offset_hz = offset_hz.clamp(-half, half);
        self.params.mode = mode.demod;
        self.mode = mode;
        let (cur_l, cur_h) = if mode_changed {
            (dl, dh)
        } else {
            (self.params.low_cut, self.params.high_cut)
        };
        let mut lo = low_cut.unwrap_or(cur_l);
        let mut hi = high_cut.unwrap_or(cur_h);
        if lo >= hi {
            (lo, hi) = (dl, dh);
        }
        // Límites razonables: el filtro no puede superar lo que la cadena puede pasar.
        let limit = if mode.demod == Mode::Wfm {
            120_000
        } else {
            12_000
        };
        self.params.low_cut = lo.clamp(-limit, limit);
        self.params.high_cut = hi.clamp(-limit, limit);
        if let Some(a) = &mut self.auto_squelch {
            // En otra frecuencia, o con otro filtro, el ruido es otro.
            a.noise = None;
        }
        self.push();
        self.remember();
    }

    /// Con `auto` el nivel lo pone `follow_noise`; hasta entonces queda el que estaba.
    pub fn set_squelch(&mut self, db: Option<f32>, auto: bool) {
        self.auto_squelch = auto.then(AutoSquelch::default);
        if !auto {
            self.params.squelch_db = db.map(|d| d.clamp(-150.0, 0.0));
        }
        self.push();
        self.remember();
    }

    /// Con `auto` se ajusta sola a la señal e ignora `db`.
    pub fn set_noise_reduction(&mut self, db: Option<f32>, auto: bool) {
        self.noise_reduction = if auto {
            Some(Reduction::Auto)
        } else {
            db.filter(|d| d.is_finite())
                .map(|d| Reduction::Fixed(d.clamp(1.0, 40.0)))
        };
        self.push();
    }

    pub fn squelch_auto(&self) -> bool {
        self.auto_squelch.is_some()
    }

    /// Ajusta el squelch automático con una fila de la cascada. Devuelve el nivel si cambió.
    pub fn follow_noise(&mut self, row: &[f32]) -> Option<f32> {
        let a = self.auto_squelch.as_mut()?;
        a.rows += 1;
        // Alcanza con medir cuatro veces por segundo.
        if a.noise.is_some() && a.rows < self.rx.fft_fps / 4 {
            return None;
        }
        a.rows = 0;
        let rate = self.rx.state().borrow().sample_rate as f64;
        let db = a.step(row, rate, &self.params)?;
        self.params.squelch_db = Some(db);
        self.push();
        Some(db)
    }

    /// Audio demodulado: se lo pasa al decodificador si hay un modo digital. Devuelve el que
    /// tiene que oír el oyente, que en la voz digital es otro.
    pub fn on_audio(&mut self, rate: u32, pcm: Vec<i16>) -> Vec<i16> {
        if rate != wsjt::RATE {
            return pcm;
        }
        let dial = self.dial();
        let Some(d) = &mut self.decoder else {
            return pcm;
        };
        d.audio(&pcm, dial);
        if d.has_voice() {
            self.voice.take(pcm.len())
        } else {
            pcm
        }
    }

    /// Llegó voz decodificada.
    pub fn on_voice(&mut self, pcm: &[i16]) {
        self.voice.push(pcm);
    }

    pub fn on_voice_problem(&mut self, problem: Option<Text>) {
        self.voice_problem = problem;
    }

    pub fn set_voice_slot(&mut self, slot: Option<u8>) {
        self.voice_slot = slot;
        self.update_dsp();
    }

    /// Frecuencia sintonizada (absoluta).
    fn dial(&self) -> u64 {
        let f = self.rx.state().borrow().center_hz as i64 + self.params.offset_hz.round() as i64;
        f.max(0) as u64
    }

    /// Si el modo es digital, el estado del decodificador para la interfaz.
    pub fn decoder_status(&self, lang: rsdr_core::Lang) -> ServerMessage {
        ServerMessage::DecoderStatus {
            mode: self.mode.digital.map(|d| d.name().to_string()),
            problem: self
                .mode
                .digital
                .and_then(|d| self.tools.problem(d))
                .or_else(|| self.voice_problem.clone())
                .map(|t| t.get(lang).to_string()),
            voice: self.decoder.as_ref().is_some_and(|d| d.has_voice()),
        }
    }

    /// Le cuenta al administrador qué se está escuchando.
    pub fn report(&self, seat: &crate::clients::Seat) {
        seat.update(|i| {
            i.receiver = self.rx.name.clone();
            i.receiver_id = self.rx.id.clone();
            i.freq = self.dial();
            i.mode = self.mode.name().into();
            i.audio = self.want_audio;
            i.listening = self.want_audio || self.digital().is_some();
        });
    }

    fn remember(&self) {
        if let Some(p) = self.profile {
            let mut tuning = Tuning::from_params(&self.params, self.mode);
            tuning.squelch_auto = self.squelch_auto();
            self.rx.remember(p, tuning);
        }
    }

    /// Los modos digitales no usan squelch ni reducción de ruido: el decodificador necesita el
    /// audio como llega.
    fn dsp_params(&self) -> DemodParams {
        let mut p = self.params.clone();
        if let Some(d) = self.mode.digital {
            p.squelch_db = None;
            p.slow_agc = d.underlying() == Mode::Cw;
        } else {
            p.noise_reduction = self.noise_reduction;
        }
        p
    }

    fn push(&mut self) {
        self.update_dsp();
        if let Some(d) = &self.dsp {
            d.update(self.dsp_params());
        }
    }
}

/// Voz digital en espera. Llega de a tramos y se oye al ritmo del audio común, con silencio
/// cuando nadie habla.
#[derive(Default)]
struct VoiceBuffer {
    pcm: VecDeque<i16>,
    playing: bool,
}

impl VoiceBuffer {
    /// Lo que se junta antes de empezar, para que no se corte entre tramo y tramo (150 ms).
    const START: usize = wsjt::RATE as usize * 150 / 1000;
    /// Más atraso que esto no sirve: se saltea lo viejo (1 s).
    const MAX: usize = wsjt::RATE as usize;

    fn push(&mut self, pcm: &[i16]) {
        self.pcm.extend(pcm);
        if self.pcm.len() > Self::MAX {
            self.pcm.drain(..self.pcm.len() - Self::START);
        }
    }

    fn take(&mut self, count: usize) -> Vec<i16> {
        self.playing |= self.pcm.len() >= Self::START;
        let ready = if self.playing {
            self.pcm.len().min(count)
        } else {
            0
        };
        let mut out: Vec<i16> = self.pcm.drain(..ready).collect();
        self.playing &= ready == count;
        out.resize(count, 0);
        out
    }
}

/// Parámetros iniciales de un modo (con el filtro propio de los digitales).
pub fn params_for(mode: ListenMode) -> DemodParams {
    let mut p = DemodParams::new(mode.demod);
    (p.low_cut, p.high_cut) = mode.passband();
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_waits_plays_and_goes_silent() {
        let mut v = VoiceBuffer::default();
        v.push(&[1; 720]);
        assert_eq!(v.take(240), vec![0; 240], "todavía junta");
        v.push(&[1; 1440]);
        for _ in 0..9 {
            assert_eq!(v.take(240), vec![1; 240]);
        }
        assert_eq!(v.take(240), vec![0; 240]);
        // Vuelve a juntar antes de seguir.
        v.push(&[1; 720]);
        assert_eq!(v.take(240), vec![0; 240]);
        // Si se atrasa mucho, no acumula.
        v.push(&vec![2; 50_000]);
        assert_eq!(v.pcm.len(), VoiceBuffer::START);
    }
}
