//! Estado de un oyente, común a los dos protocolos: receptor elegido, demodulación, audio y
//! decodificación de modos digitales.

use crate::ReceiverHandle;
use crate::decode::afsk::AfskDemod;
use crate::decode::ais::AisDecoder;
use crate::decode::wsjt::{self, Chopper, Tools};
use crate::decode::{DigitalMode, ListenMode};
use crate::dsp::{ClientDsp, DspOutput};
use rsdr_core::protocol::ServerMessage;
use rsdr_dsp::{DemodParams, Mode};
use std::sync::Arc;
use tokio::sync::mpsc;

pub struct Listener {
    pub rx: Arc<ReceiverHandle>,
    pub params: DemodParams,
    /// Modo pedido (los digitales usan `params.mode` como modo de base).
    pub mode: ListenMode,
    dsp: Option<ClientDsp>,
    /// El oyente pidió escuchar el audio.
    want_audio: bool,
    tx: mpsc::Sender<DspOutput>,
    /// Último perfil visto, para reiniciar la sintonía al cambiarlo.
    profile: Option<usize>,
    tools: Arc<Tools>,
    chopper: Option<Chopper>,
    /// Demodulador de APRS (modo `packet`).
    afsk: Option<AfskDemod>,
    /// Decodificador de AIS (lee el IQ del receptor en su propio hilo).
    ais: Option<AisDecoder>,
}

impl Listener {
    pub fn new(rx: Arc<ReceiverHandle>, tools: Arc<Tools>) -> (Self, mpsc::Receiver<DspOutput>) {
        let (tx, out) = mpsc::channel(64);
        let mode = rx.profile_mode(0);
        let params = params_for(mode);
        (
            Self {
                rx,
                params,
                mode,
                dsp: None,
                want_audio: false,
                tx,
                profile: None,
                tools,
                chopper: None,
                afsk: None,
                ais: None,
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

    pub fn digital(&self) -> Option<DigitalMode> {
        self.mode.digital
    }

    /// La demodulación corre si alguien escucha o si hay que decodificar.
    fn update_dsp(&mut self) {
        // AIS no necesita el audio: solo corre la demodulación si alguien escucha.
        let need =
            self.want_audio || (self.decoding() && self.mode.digital != Some(DigitalMode::Ais));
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
        let want = self.mode.digital.filter(|_| self.decoding());
        let wsjt = want.filter(|d| d.is_wsjt());
        if self.chopper.as_ref().map(|c| c.mode()) != wsjt {
            self.chopper = wsjt.map(Chopper::new);
        }
        let ais = want == Some(DigitalMode::Ais);
        if ais != self.ais.is_some() {
            self.ais = ais.then(|| AisDecoder::spawn(&self.rx, self.tx.clone()));
        }
        let packet = want == Some(DigitalMode::Packet);
        if packet != self.afsk.is_some() {
            self.afsk = packet.then(|| AfskDemod::new(wsjt::RATE));
        }
    }

    fn decoding(&self) -> bool {
        self.mode
            .digital
            .is_some_and(|d| !d.is_wsjt() || self.tools.program(d).is_some())
    }

    /// Cambia de receptor (vuelve a arrancar la demodulación si estaba encendida).
    pub fn switch_receiver(&mut self, rx: Arc<ReceiverHandle>) {
        self.dsp = None;
        self.chopper = None;
        self.ais = None;
        self.rx = rx;
        self.profile = None;
        self.update_dsp();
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
        self.chopper = None;
        self.afsk = None;
        // Al conectarse, se retoma la sintonía de la última persona que usó este perfil.
        if first && let Some((p, mode)) = self.rx.last_tuning(profile) {
            self.params = p;
            self.mode = mode;
        } else {
            let squelch = self.rx.profile_squelch(profile).or(self.params.squelch_db);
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
            self.chopper = None;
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
        self.push();
        self.remember();
    }

    pub fn set_squelch(&mut self, db: Option<f32>) {
        self.params.squelch_db = db.map(|d| d.clamp(-150.0, 0.0));
        self.push();
        self.remember();
    }

    /// Audio demodulado: lo acumula para el decodificador si hay un modo digital.
    pub fn on_audio(&mut self, rate: u32, pcm: &[i16]) {
        if rate != wsjt::RATE {
            return;
        }
        if let Some(afsk) = self.afsk.as_mut() {
            let audio: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32768.0).collect();
            let frames = afsk.process(&audio);
            if !frames.is_empty() {
                let freq = self.dial();
                for f in frames {
                    if let Some(d) = crate::decode::aprs::to_decoded(&f, wsjt::now_ms(), freq) {
                        let _ = self.tx.try_send(DspOutput::Decoded(Box::new(d)));
                    }
                }
            }
            return;
        }
        let Some(chopper) = self.chopper.as_mut() else {
            return;
        };
        if let Some(cycle) = chopper.push(pcm, wsjt::now_ms()) {
            let dial = self.dial();
            wsjt::spawn_decode(self.tools.clone(), cycle, dial, self.tx.clone());
        }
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
                .map(|t| t.get(lang).to_string()),
        }
    }

    fn remember(&self) {
        if let Some(p) = self.profile {
            self.rx.remember(p, &self.params, self.mode);
        }
    }

    /// Los modos digitales no usan squelch: el decodificador necesita el ruido de fondo.
    fn dsp_params(&self) -> DemodParams {
        let mut p = self.params.clone();
        if self.mode.digital.is_some() {
            p.squelch_db = None;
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

/// Parámetros iniciales de un modo (con el filtro propio de los digitales).
pub fn params_for(mode: ListenMode) -> DemodParams {
    let mut p = DemodParams::new(mode.demod);
    (p.low_cut, p.high_cut) = mode.passband();
    p
}
