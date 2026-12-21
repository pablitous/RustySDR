//! Modos que entregan texto corrido, letra por letra (RTTY y los que se sumen).

use super::{Context, Decoder, DigitalMode};
use crate::dsp::DspOutput;
use tokio::sync::mpsc;

/// De audio a texto. Es lo único que tiene que implementar un modo de texto.
pub trait TextDecoder: Send + Sync {
    /// Procesa audio (−1 a 1, a `wsjt::RATE`) y agrega a `out` lo que decodificó.
    fn process(&mut self, audio: &[f32], out: &mut String);
    /// Cambió la frecuencia: lo que venía a medias no sirve.
    fn reset(&mut self);
}

pub struct TextMode<T> {
    mode: DigitalMode,
    inner: T,
    tx: mpsc::Sender<DspOutput>,
}

impl<T: TextDecoder> TextMode<T> {
    pub fn new(mode: DigitalMode, inner: T, ctx: &Context) -> Self {
        Self {
            mode,
            inner,
            tx: ctx.tx.clone(),
        }
    }
}

impl<T: TextDecoder> Decoder for TextMode<T> {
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
