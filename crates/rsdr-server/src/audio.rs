//! Compresión del audio que se manda a cada oyente: ADPCM u Opus.

use rsdr_core::config::{AudioCodec, AudioQuality};
use rsdr_core::protocol::audio_flags;
use rsdr_dsp::adpcm::AdpcmEncoder;

/// Cuánto audio va en cada trama de Opus: con tramas más cortas, lo que ocupan las cabeceras de la
/// red pesa tanto como el audio.
const OPUS_MS: usize = 60;

pub enum AudioEncoder {
    Adpcm(AdpcmEncoder),
    Opus(Box<OpusStream>),
}

pub struct OpusStream {
    encoder: ropus::Encoder,
    pending: Vec<i16>,
    frame: usize,
}

impl OpusStream {
    /// Lo que dura una trama, en muestras de 48 kHz, que es como cuenta Ogg.
    pub const PACKET_48K: u64 = OPUS_MS as u64 * 48;

    /// `rate` tiene que ser una de las que acepta Opus (8, 12, 16, 24 o 48 kHz).
    pub fn new(rate: u32, bits: u32) -> Option<Self> {
        let encoder =
            ropus::Encoder::builder(rate, ropus::Channels::Mono, ropus::Application::Audio)
                .bitrate(ropus::Bitrate::Bits(bits))
                .build()
                .map_err(|e| tracing::warn!("Opus a {rate} Hz: {e}"))
                .ok()?;
        Some(Self {
            encoder,
            pending: Vec::new(),
            frame: rate as usize * OPUS_MS / 1000,
        })
    }

    /// Cuánto silencio agregar para que salga todo, con el atraso del codificador (en muestras de 48 kHz).
    pub fn padding(&self, delay_48k: u64) -> usize {
        let missing = self.frame - self.pending.len();
        let enough = missing as u64 * Self::PACKET_48K >= delay_48k * self.frame as u64;
        if self.pending.is_empty() || enough {
            missing
        } else {
            missing + self.frame
        }
    }

    /// Suma audio; devuelve las tramas que se completaron.
    pub fn push(&mut self, pcm: &[i16]) -> Vec<Vec<u8>> {
        self.pending.extend_from_slice(pcm);
        let mut out = Vec::new();
        while self.pending.len() >= self.frame {
            let mut packet = vec![0; 4000];
            match self
                .encoder
                .encode(&self.pending[..self.frame], &mut packet)
            {
                Ok(n) => {
                    packet.truncate(n);
                    out.push(packet);
                }
                Err(e) => tracing::debug!("Opus: {e}"),
            }
            self.pending.drain(..self.frame);
        }
        out
    }
}

/// Bits por segundo: la FM comercial (48 kHz) necesita más que la voz.
pub fn opus_bits(rate: u32, quality: AudioQuality) -> u32 {
    let (voice, wide) = match quality {
        AudioQuality::Low => (12_000, 40_000),
        AudioQuality::Normal => (18_000, 64_000),
        AudioQuality::High => (28_000, 96_000),
    };
    if rate > 16_000 { wide } else { voice }
}

impl AudioEncoder {
    pub fn new(codec: AudioCodec, quality: AudioQuality, rate: u32) -> Self {
        (codec == AudioCodec::Opus)
            .then(|| OpusStream::new(rate, opus_bits(rate, quality)))
            .flatten()
            .map_or_else(
                || Self::Adpcm(AdpcmEncoder::default()),
                |o| Self::Opus(Box::new(o)),
            )
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Adpcm(_) => "adpcm",
            Self::Opus(_) => "opus",
        }
    }

    pub fn flag(&self) -> u8 {
        match self {
            Self::Adpcm(_) => audio_flags::ADPCM,
            Self::Opus(_) => audio_flags::OPUS,
        }
    }

    pub fn push(&mut self, pcm: &[i16]) -> Vec<Vec<u8>> {
        match self {
            Self::Adpcm(a) => vec![a.encode_frame(pcm)],
            Self::Opus(o) => o.push(pcm),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_keeps_the_tone_with_less_data() {
        for (rate, tone) in [(12_000u32, 1000.0), (48_000, 5000.0)] {
            let mut enc = AudioEncoder::new(AudioCodec::Opus, AudioQuality::Normal, rate);
            assert_eq!(enc.name(), "opus");
            let mut dec = ropus::Decoder::new(rate, ropus::Channels::Mono).unwrap();
            let step = std::f64::consts::TAU * tone / f64::from(rate);
            let pcm: Vec<i16> = (0..rate * 3)
                .map(|i| ((f64::from(i) * step).sin() * 12_000.0) as i16)
                .collect();
            let (mut bytes, mut out) = (0, Vec::new());
            for chunk in pcm.chunks(rate as usize / 50) {
                for p in enc.push(chunk) {
                    bytes += p.len();
                    let mut pcm = vec![0i16; 5760];
                    let n = dec.decode(&p, &mut pcm, ropus::DecodeMode::Normal).unwrap();
                    out.extend_from_slice(&pcm[..n]);
                }
            }
            assert_eq!(out.len(), pcm.len());
            let kbit = bytes * 8 / 3000;
            let adpcm = rate as usize * 4 / 1000;
            assert!(kbit < adpcm / 2, "{kbit} kbit/s contra {adpcm}");
            // Casi toda la energía sigue en el tono.
            let tail = &out[out.len() / 2..];
            let (mut re, mut im, mut all) = (0.0, 0.0, 0.0);
            for (i, x) in tail.iter().enumerate() {
                let x = f64::from(*x);
                re += x * (i as f64 * step).cos();
                im += x * (i as f64 * step).sin();
                all += x * x;
            }
            let share = 2.0 * (re * re + im * im) / tail.len() as f64 / all;
            assert!(share > 0.95, "{rate}: {share}");
        }
    }

    #[test]
    fn other_rates_fall_back() {
        let enc = AudioEncoder::new(AudioCodec::Opus, AudioQuality::High, 11_025);
        assert_eq!(enc.name(), "adpcm");
    }
}
