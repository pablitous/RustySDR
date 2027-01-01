//! Modos que avisan de algo puntual: una llamada a un barco, un avión o una radio, una alerta.
//! Cada aviso es un título y una lista de datos, en los dos idiomas, y todos se muestran igual.

use super::{Context, Decoder, DigitalMode, dsc, eas, selcal, tones, wsjt};
use crate::aircraft::AircraftList;
use crate::dsp::DspOutput;
use rsdr_core::Text;
use rsdr_core::protocol::{Decoded, Report};
use std::sync::Arc;
use tokio::sync::mpsc;

/// Un aviso recibido.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notice {
    pub report: Report,
    /// El mensaje en una línea, sin traducir.
    pub msg: String,
    pub callsign: Option<String>,
    pub callee: Option<String>,
    /// Latitud y longitud.
    pub position: Option<(f64, f64)>,
}

impl Notice {
    pub fn new(title: Text, msg: impl Into<String>) -> Self {
        Self {
            report: Report {
                title,
                ..Default::default()
            },
            msg: msg.into(),
            ..Default::default()
        }
    }

    pub fn field(&mut self, name: Text, value: Text) {
        self.report.fields.push((name, value));
    }

    pub fn decoded(self, mode: DigitalMode, freq: u64, time: i64) -> Decoded {
        Decoded {
            mode: mode.name().into(),
            time,
            freq,
            msg: self.msg,
            callsign: self.callsign,
            callee: self.callee,
            lat: self.position.map(|p| p.0),
            lon: self.position.map(|p| p.1),
            report: Some(self.report),
            ..Default::default()
        }
    }
}

/// De audio a avisos. Es lo único que tiene que implementar un modo de estos.
pub trait NoticeDecoder: Send + Sync {
    /// Procesa audio (−1 a 1, a `wsjt::RATE`).
    fn process(&mut self, audio: &[f32], out: &mut Vec<Notice>);
    /// Cambió la frecuencia: lo que venía a medias no sirve.
    fn reset(&mut self);
}

/// Decodificador de un modo de avisos, o `None` si el modo es de otra clase. `center`: tono en el
/// que se oye la frecuencia sintonizada en los modos sobre CW.
pub fn decoder(mode: DigitalMode, center: f32) -> Option<Box<dyn NoticeDecoder>> {
    let rate = wsjt::RATE as f32;
    match mode {
        DigitalMode::Dsc => Some(Box::new(dsc::Dsc::hf(rate, center))),
        DigitalMode::DscVhf => Some(Box::new(dsc::Dsc::vhf(rate))),
        DigitalMode::Selcal | DigitalMode::SelcalUsb => Some(Box::new(selcal::Selcal::new(rate))),
        DigitalMode::Tones => Some(Box::new(tones::Tones::new(rate))),
        DigitalMode::Eas => Some(Box::new(eas::Eas::new(rate))),
        _ => None,
    }
}

pub struct NoticeMode {
    mode: DigitalMode,
    inner: Box<dyn NoticeDecoder>,
    tx: mpsc::Sender<DspOutput>,
    /// Para decir de qué avión es cada código, en SELCAL.
    aircraft: Option<Arc<AircraftList>>,
}

impl NoticeMode {
    pub fn new(mode: DigitalMode, inner: Box<dyn NoticeDecoder>, ctx: &Context) -> Self {
        let selcal = matches!(mode, DigitalMode::Selcal | DigitalMode::SelcalUsb);
        let aircraft = selcal.then(|| ctx.aircraft.clone());
        if let Some(a) = &aircraft {
            a.refresh();
        }
        Self {
            mode,
            inner,
            tx: ctx.tx.clone(),
            aircraft,
        }
    }
}

impl Decoder for NoticeMode {
    fn audio(&mut self, pcm: &[i16], dial: u64) {
        let audio: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32768.0).collect();
        let mut found = Vec::new();
        self.inner.process(&audio, &mut found);
        for mut n in found {
            if let Some(a) = &self.aircraft {
                let code = n.msg.clone();
                a.identify(&code, &mut n);
            }
            let d = n.decoded(self.mode, dial, wsjt::now_ms());
            // Si el oyente no da abasto, se pierde el mensaje en vez de trabar el audio.
            let _ = self.tx.try_send(DspOutput::Decoded(Box::new(d)));
        }
    }

    fn retune(&mut self) {
        self.inner.reset();
    }
}

/// Lo que comparten los tests de estos modos.
#[cfg(test)]
pub mod testing {
    use super::*;

    pub const RATE: f32 = 12_000.0;

    pub fn run(d: &mut dyn NoticeDecoder, audio: &[f32]) -> Vec<Notice> {
        let mut out = Vec::new();
        for b in audio.chunks(240) {
            d.process(b, &mut out);
        }
        out
    }

    /// Grabaciones reales: `NOTICE_RAW=archivo.raw` (16 bits, 12 kHz) y `NOTICE_MODE=dsc`.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let var = |n: &str| std::env::var(n).unwrap();
        let raw = std::fs::read(var("NOTICE_RAW")).unwrap();
        let audio: Vec<f32> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
            .collect();
        let center = std::env::var("NOTICE_CENTER").map_or(700.0, |c| c.parse().unwrap());
        let mut d = decoder(var("NOTICE_MODE").parse().unwrap(), center).unwrap();
        for n in run(&mut *d, &audio) {
            println!("{}: {}", n.report.title, n.msg);
            for (k, v) in &n.report.fields {
                println!("    {k}: {v}");
            }
        }
    }
}
