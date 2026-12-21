//! Modos que entregan texto corrido, letra por letra (CW, RTTY, PSK, NAVTEX).

use super::{Context, Decoder, DigitalMode, cw, navtex, psk, rtty, wsjt};
use crate::dsp::DspOutput;
use tokio::sync::mpsc;

/// De audio a texto. Es lo único que tiene que implementar un modo de texto.
pub trait TextDecoder: Send + Sync {
    /// Procesa audio (−1 a 1, a `wsjt::RATE`) y agrega a `out` lo que decodificó.
    fn process(&mut self, audio: &[f32], out: &mut String);
    /// Cambió la frecuencia: lo que venía a medias no sirve.
    fn reset(&mut self);
}

/// Decodificador de un modo de texto con la señal centrada en `center` Hz, o `None` si el modo
/// no es de texto.
pub fn decoder(mode: DigitalMode, center: f32) -> Option<Box<dyn TextDecoder>> {
    let rate = wsjt::RATE as f32;
    let rtty = |shift_hz, baud, inverted| -> Option<Box<dyn TextDecoder>> {
        let params = rtty::Params {
            shift_hz,
            baud,
            inverted,
            unshift_on_space: mode == DigitalMode::Rtty170,
        };
        Some(Box::new(rtty::Rtty::new(rate, center, params)))
    };
    match mode {
        DigitalMode::Rtty170 => rtty(170.0, 45.45, false),
        DigitalMode::Rtty450 => rtty(450.0, 50.0, true),
        DigitalMode::Rtty85 => rtty(85.0, 50.0, true),
        DigitalMode::CwDecoder => Some(Box::new(cw::Cw::new(rate, center))),
        DigitalMode::Bpsk31 => Some(Box::new(psk::Psk::new(rate, center, 31.25))),
        DigitalMode::Bpsk63 => Some(Box::new(psk::Psk::new(rate, center, 62.5))),
        DigitalMode::Navtex => Some(Box::new(navtex::Navtex::new(rate, center))),
        _ => None,
    }
}

pub struct TextMode {
    mode: DigitalMode,
    inner: Box<dyn TextDecoder>,
    tx: mpsc::Sender<DspOutput>,
}

impl TextMode {
    pub fn new(mode: DigitalMode, inner: Box<dyn TextDecoder>, ctx: &Context) -> Self {
        Self {
            mode,
            inner,
            tx: ctx.tx.clone(),
        }
    }
}

impl Decoder for TextMode {
    fn audio(&mut self, pcm: &[i16], _dial: u64) {
        let audio: Vec<f32> = pcm.iter().map(|&s| s as f32 / 32768.0).collect();
        let mut text = String::new();
        self.inner.process(&audio, &mut text);
        if !text.is_empty() {
            let mode = self.mode;
            let _ = self.tx.try_send(DspOutput::Text { mode, text });
        }
    }

    fn retune(&mut self) {
        self.inner.reset();
    }
}

/// Lo que comparten los tests de los modos de texto.
#[cfg(test)]
pub mod testing {
    use super::*;

    pub const RATE: f32 = 12_000.0;

    /// Ruido blanco repetible, de varianza `sigma²`.
    pub fn noise(sigma: f32) -> impl FnMut() -> f32 {
        let mut s = 0x1234_5678_9abc_def0u64;
        move || {
            let sum: f32 = (0..12)
                .map(|_| {
                    s ^= s << 13;
                    s ^= s >> 7;
                    s ^= s << 17;
                    (s >> 40) as f32 / (1u64 << 24) as f32
                })
                .sum();
            (sum - 6.0) * sigma
        }
    }

    pub fn run(d: &mut dyn TextDecoder, audio: &[f32]) -> String {
        let mut out = String::new();
        for b in audio.chunks(240) {
            d.process(b, &mut out);
        }
        out
    }

    /// Grabaciones reales: `TEXT_RAW=archivo.raw` (16 bits, 12 kHz), `TEXT_MODE=navtex` y
    /// `TEXT_CENTER=1000`, o varios separados por comas.
    #[test]
    #[ignore = "necesita una grabación"]
    fn real_recording() {
        let var = |n: &str| std::env::var(n).unwrap();
        let raw = std::fs::read(var("TEXT_RAW")).unwrap();
        let audio: Vec<f32> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
            .collect();
        let mode: DigitalMode = var("TEXT_MODE").parse().unwrap();
        for center in var("TEXT_CENTER").split(',') {
            let mut d = decoder(mode, center.parse().unwrap()).unwrap();
            println!("{center} <<<{}>>>", run(&mut *d, &audio));
        }
    }
}
