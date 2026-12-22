//! Cadena de demodulación de un oyente: desplazar → decimar → filtro de canal →
//! demodular → remuestrear a la tasa de audio → AGC / squelch.

use crate::agc::Agc;
use crate::denoise::{Denoiser, Reduction};
use crate::fir::{ComplexFir, Decimator, complex_bandpass, smooth_decimation};
use crate::nco::Shifter;
use crate::resample::Resampler;
use num_complex::Complex32;
use std::f32::consts::PI;
use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Am,
    /// AM sincrónica: un PLL se engancha a la portadora (menos distorsión con fading selectivo).
    Sam,
    Nfm,
    Wfm,
    Usb,
    Lsb,
    Cw,
}

impl Mode {
    pub const ALL: [Mode; 7] = [
        Mode::Am,
        Mode::Sam,
        Mode::Nfm,
        Mode::Wfm,
        Mode::Usb,
        Mode::Lsb,
        Mode::Cw,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Am => "am",
            Mode::Sam => "sam",
            Mode::Nfm => "nfm",
            Mode::Wfm => "wfm",
            Mode::Usb => "usb",
            Mode::Lsb => "lsb",
            Mode::Cw => "cw",
        }
    }

    /// Filtro por defecto (Hz respecto de la frecuencia sintonizada).
    pub fn default_passband(self) -> (i32, i32) {
        match self {
            Mode::Am | Mode::Sam => (-4000, 4000),
            Mode::Nfm => (-6000, 6000),
            Mode::Wfm => (-100_000, 100_000),
            Mode::Usb => (300, 2700),
            Mode::Lsb => (-2700, -300),
            Mode::Cw => (-250, 250),
        }
    }

    /// Tasa mínima de la frecuencia intermedia.
    fn if_min(self) -> f64 {
        match self {
            Mode::Wfm => 200_000.0,
            Mode::Nfm => 24_000.0,
            _ => 12_000.0,
        }
    }

    /// Tasa del audio entregado al cliente.
    pub fn audio_rate(self) -> u32 {
        if self == Mode::Wfm { 48_000 } else { 12_000 }
    }

    /// Ancho de banda de audio útil.
    fn audio_cutoff(self) -> f64 {
        match self {
            Mode::Wfm => 15_000.0,
            Mode::Nfm => 4_000.0,
            _ => 5_000.0,
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Mode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Mode::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(s))
            .ok_or_else(|| format!("modo desconocido: {s}"))
    }
}

/// Parámetros que el oyente puede cambiar.
#[derive(Clone, Debug, PartialEq)]
pub struct DemodParams {
    pub mode: Mode,
    /// Desplazamiento respecto del centro del receptor.
    pub offset_hz: f64,
    pub low_cut: i32,
    pub high_cut: i32,
    /// Nivel de squelch en dBFS; `None` = abierto.
    pub squelch_db: Option<f32>,
    /// Constante de de-énfasis para WFM (50 µs en Europa/Argentina, 75 µs en EE. UU.).
    pub wfm_deemphasis_us: f32,
    /// AGC de caída lenta, para decodificar texto.
    pub slow_agc: bool,
    /// Reducción de ruido; `None` = apagada. En WFM no se usa.
    pub noise_reduction: Option<Reduction>,
}

impl DemodParams {
    pub fn new(mode: Mode) -> Self {
        let (low_cut, high_cut) = mode.default_passband();
        Self {
            mode,
            offset_hz: 0.0,
            low_cut,
            high_cut,
            squelch_db: None,
            wfm_deemphasis_us: 50.0,
            slow_agc: false,
            noise_reduction: None,
        }
    }
}

pub struct DemodChain {
    in_rate: f64,
    params: DemodParams,
    if_rate: f64,
    shifter: Shifter,
    decimator: Decimator,
    /// Banda (Hz a cada lado) que el decimador deja pasar intacta.
    protect: f64,
    channel: Option<ComplexFir>,
    bfo: Shifter,
    resampler: Resampler,
    agc: Option<Agc>,
    denoiser: Option<Denoiser>,
    gains: Vec<f32>,
    prev: Complex32,
    dc: f32,
    deemph: f32,
    deemph_alpha: f32,
    level: f32,
    squelch_open: bool,
    work: Vec<Complex32>,
    demod: Vec<f32>,
    /// FM ancha demodulada sin de-énfasis: además del audio trae el RDS.
    mpx: Vec<f32>,
    pll: Pll,
}

/// PLL de segundo orden para la portadora de SAM (rango de captura ±1 kHz).
#[derive(Default)]
struct Pll {
    phase: f32,
    freq: f32,
    alpha: f32,
    beta: f32,
    max_freq: f32,
}

impl Pll {
    fn new(rate: f64) -> Self {
        let wn = 2.0 * PI * 30.0 / rate as f32;
        Self {
            alpha: 2.0 * 0.707 * wn,
            beta: wn * wn,
            max_freq: 2.0 * PI * 1000.0 / rate as f32,
            ..Default::default()
        }
    }

    /// Devuelve la muestra con la portadora llevada a 0 Hz y fase 0.
    fn lock(&mut self, c: Complex32) -> Complex32 {
        let y = c * Complex32::from_polar(1.0, -self.phase);
        let err = y.im.atan2(y.re);
        self.freq = (self.freq + self.beta * err).clamp(-self.max_freq, self.max_freq);
        self.phase = (self.phase + self.freq + self.alpha * err).rem_euclid(2.0 * PI);
        y
    }
}

/// Banda que tiene que conservar el decimador para el filtro pedido.
fn protect_hz(p: &DemodParams, if_rate: f64) -> f64 {
    let edge = p.low_cut.unsigned_abs().max(p.high_cut.unsigned_abs());
    (edge as f64 + 1000.0).min(if_rate * 0.45)
}

/// Coeficientes del filtro de canal. El largo depende solo del modo, no de los cortes.
fn channel_taps(p: &DemodParams, if_rate: f64) -> Vec<Complex32> {
    let (lo, hi) = (p.low_cut as f32, p.high_cut as f32);
    // CW: el filtro se centra en el tono de 700 Hz que se escucha.
    let (lo, hi, transition) = if p.mode == Mode::Cw {
        (lo + 700.0, hi + 700.0, 100.0)
    } else {
        (lo, hi, 300.0)
    };
    complex_bandpass(if_rate as f32, lo, hi, transition)
}

/// La red neuronal borra los tonos de CW, así que es solo para los modos de voz.
fn denoiser(p: &DemodParams) -> Option<Denoiser> {
    let reduction = p.noise_reduction.filter(|_| p.mode != Mode::Wfm)?;
    Some(Denoiser::new(p.mode != Mode::Cw, reduction))
}

impl DemodChain {
    pub fn new(in_rate: f64, params: DemodParams) -> Self {
        let mode = params.mode;
        let decim = smooth_decimation((in_rate / mode.if_min()).floor() as usize);
        let if_rate = in_rate / decim as f64;
        let protect = protect_hz(&params, if_rate);
        let channel = (mode != Mode::Wfm).then(|| ComplexFir::new(channel_taps(&params, if_rate)));
        let bfo = Shifter::new(if_rate, if mode == Mode::Cw { 700.0 } else { 0.0 });
        let audio_rate = mode.audio_rate() as f64;
        let resampler = Resampler::new(if_rate, audio_rate, mode.audio_cutoff());
        let mut agc = matches!(
            mode,
            Mode::Am | Mode::Sam | Mode::Usb | Mode::Lsb | Mode::Cw
        )
        .then(|| Agc::new(audio_rate as f32));
        if let Some(agc) = &mut agc {
            agc.set_slow(params.slow_agc);
        }
        let tau = params.wfm_deemphasis_us * 1e-6;
        let deemph_alpha = 1.0 - (-1.0 / (tau * if_rate as f32)).exp();
        Self {
            in_rate,
            shifter: Shifter::new(in_rate, -params.offset_hz),
            decimator: Decimator::new(in_rate, decim, protect),
            protect,
            channel,
            bfo,
            resampler,
            agc,
            denoiser: denoiser(&params),
            gains: Vec::new(),
            if_rate,
            params,
            prev: Complex32::new(1.0, 0.0),
            dc: 0.0,
            deemph: 0.0,
            deemph_alpha,
            level: -150.0,
            squelch_open: true,
            work: Vec::new(),
            demod: Vec::new(),
            mpx: Vec::new(),
            pll: Pll::new(if_rate),
        }
    }

    pub fn params(&self) -> &DemodParams {
        &self.params
    }

    pub fn if_rate(&self) -> f64 {
        self.if_rate
    }

    pub fn audio_rate(&self) -> u32 {
        self.params.mode.audio_rate()
    }

    /// Nivel de la señal en el canal (dBFS), para el S-meter.
    pub fn level_db(&self) -> f32 {
        self.level
    }

    /// Los dB que eligió la reducción de ruido automática, si está puesta.
    pub fn auto_reduction_db(&self) -> Option<f32> {
        self.denoiser.as_ref()?.auto_db()
    }

    /// La señal completa del último bloque de WFM, a la tasa `if_rate` (vacía en otros modos).
    pub fn mpx(&self) -> &[f32] {
        &self.mpx
    }

    /// Aplica nuevos parámetros. Cambiar la frecuencia, el squelch o el filtro no corta el audio
    /// ni reinicia el AGC; cambiar el modo (o el filtro en WFM) reconstruye la cadena.
    pub fn update(&mut self, p: DemodParams) {
        let filter_changed = p.low_cut != self.params.low_cut || p.high_cut != self.params.high_cut;
        if p.mode != self.params.mode
            || p.wfm_deemphasis_us != self.params.wfm_deemphasis_us
            || (filter_changed && self.channel.is_none())
        {
            *self = DemodChain::new(self.in_rate, p);
            return;
        }
        if filter_changed {
            let need = protect_hz(&p, self.if_rate);
            if need > self.protect {
                // Con margen, para no rehacer el decimador en cada paso de un arrastre.
                self.protect = (need + 1000.0).min(self.if_rate * 0.45);
                let decim = (self.in_rate / self.if_rate).round() as usize;
                self.decimator = Decimator::new(self.in_rate, decim, self.protect);
            }
            if let Some(ch) = &mut self.channel {
                ch.set_taps(channel_taps(&p, self.if_rate));
            }
        }
        // El AGC lento tardaría en acomodarse a otra señal: al sintonizar empieza de nuevo.
        let retuned = p.slow_agc && p.offset_hz != self.params.offset_hz;
        if let Some(agc) = &mut self.agc
            && (retuned || p.slow_agc != self.params.slow_agc)
        {
            agc.set_slow(p.slow_agc);
        }
        match (&mut self.denoiser, p.noise_reduction) {
            (Some(d), Some(reduction)) => {
                d.set(reduction);
                // En un ajuste fino el ruido es el mismo.
                if (p.offset_hz - self.params.offset_hz).abs() > 1_000.0 {
                    d.retune();
                }
            }
            (None, None) => {}
            _ => self.denoiser = denoiser(&p),
        }
        self.shifter.set(self.in_rate, -p.offset_hz);
        self.params = p;
    }

    /// Procesa IQ a la tasa del receptor y agrega audio (−1..1) a `out`.
    pub fn process(&mut self, iq: &[Complex32], out: &mut Vec<f32>) {
        self.mpx.clear();
        let mut shifted = iq.to_vec();
        self.shifter.process_in_place(&mut shifted);
        self.work.clear();
        self.decimator.process(&shifted, &mut self.work);
        // CW: se sube la portadora a 700 Hz antes del filtro, para oírla como tono.
        if !self.bfo.is_zero() {
            self.bfo.process_in_place(&mut self.work);
        }
        if let Some(ch) = &mut self.channel {
            ch.process_in_place(&mut self.work);
        }
        if self.work.is_empty() {
            return;
        }

        let power = self.work.iter().map(|c| c.norm_sqr()).sum::<f32>() / self.work.len() as f32;
        let db = 10.0 * power.max(1e-20).log10();
        self.level += (db - self.level) * 0.3;

        self.demod.clear();
        match self.params.mode {
            Mode::Am => {
                for c in &self.work {
                    let env = c.norm();
                    self.dc += (env - self.dc) * 0.001;
                    self.demod.push(env - self.dc);
                }
            }
            Mode::Sam => {
                for &c in &self.work {
                    let y = self.pll.lock(c);
                    self.dc += (y.re - self.dc) * 0.001;
                    self.demod.push(y.re - self.dc);
                }
            }
            Mode::Nfm | Mode::Wfm => {
                let max_dev = if self.params.mode == Mode::Wfm {
                    75_000.0
                } else {
                    5_000.0
                };
                let scale = self.if_rate as f32 / (2.0 * PI * max_dev);
                let wfm = self.params.mode == Mode::Wfm;
                for &c in &self.work {
                    let d = (c * self.prev.conj()).arg() * scale;
                    self.prev = c;
                    if wfm {
                        self.mpx.push(d);
                        self.deemph += (d - self.deemph) * self.deemph_alpha;
                        self.demod.push(self.deemph);
                    } else {
                        self.demod.push(d);
                    }
                }
            }
            Mode::Usb | Mode::Lsb | Mode::Cw => {
                self.demod.extend(self.work.iter().map(|c| c.re));
            }
        }

        let start = out.len();
        self.resampler.process(&self.demod, out);
        let audio = &mut out[start..];
        if let Some(d) = &mut self.denoiser {
            self.gains.clear();
            match &mut self.agc {
                Some(agc) => agc.gains(audio, &mut self.gains),
                None => self.gains.resize(audio.len(), 0.7),
            }
            d.process(audio, &self.gains);
        } else if let Some(agc) = &mut self.agc {
            agc.process_in_place(audio);
        } else {
            audio
                .iter_mut()
                .for_each(|x| *x = (*x * 0.7).clamp(-1.0, 1.0));
        }

        // Squelch con histéresis de 3 dB.
        self.squelch_open = match self.params.squelch_db {
            None => true,
            Some(th) if self.squelch_open => self.level > th - 3.0,
            Some(th) => self.level > th,
        };
        if !self.squelch_open {
            audio.fill(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 2_400_000.0;

    /// Señal de prueba: portadora en `offset` modulada por `modulate(t)`.
    fn signal(offset: f64, secs: f64, modulate: impl Fn(f64) -> Complex32) -> Vec<Complex32> {
        let n = (RATE * secs) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / RATE;
                let carrier =
                    Complex32::from_polar(1.0, (2.0 * std::f64::consts::PI * offset * t) as f32);
                carrier * modulate(t)
            })
            .collect()
    }

    /// Frecuencia dominante del audio contando cruces por cero.
    fn dominant_hz(audio: &[f32], rate: f64) -> f64 {
        let mean = audio.iter().sum::<f32>() / audio.len() as f32;
        let crossings = audio
            .windows(2)
            .filter(|w| (w[0] - mean) < 0.0 && (w[1] - mean) >= 0.0)
            .count();
        crossings as f64 * rate / audio.len() as f64
    }

    fn run(mode: Mode, offset: f64, sig: &[Complex32]) -> Vec<f32> {
        let mut p = DemodParams::new(mode);
        p.offset_hz = offset;
        let mut chain = DemodChain::new(RATE, p);
        let mut out = Vec::new();
        for block in sig.chunks(24_000) {
            chain.process(block, &mut out);
        }
        let skip = out.len() / 4;
        out[skip..].to_vec()
    }

    #[test]
    fn am_recovers_tone() {
        let sig = signal(150_000.0, 0.5, |t| {
            Complex32::new(
                0.5 * (1.0 + 0.6 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin() as f32),
                0.0,
            )
        });
        let audio = run(Mode::Am, 150_000.0, &sig);
        let f = dominant_hz(&audio, 12_000.0);
        assert!((f - 1000.0).abs() < 30.0, "AM: {f} Hz");
    }

    #[test]
    fn sam_locks_to_offset_carrier() {
        // Portadora corrida 120 Hz respecto de la sintonía: el PLL la sigue.
        let sig = signal(150_120.0, 1.0, |t| {
            Complex32::new(
                1.0 + 0.5 * (2.0 * std::f64::consts::PI * 400.0 * t).sin() as f32,
                0.0,
            )
        });
        let audio = run(Mode::Sam, 150_000.0, &sig);
        let tail = &audio[audio.len() / 2..];
        let f = dominant_hz(tail, 12_000.0);
        assert!((f - 400.0).abs() < 20.0, "tono {f}");
    }

    #[test]
    fn nfm_recovers_tone() {
        // Desviación de 3 kHz con un tono de 800 Hz.
        let sig = signal(-300_000.0, 0.5, |t| {
            let phase = 3000.0 / 800.0 * (2.0 * std::f64::consts::PI * 800.0 * t).sin();
            Complex32::from_polar(0.3, phase as f32)
        });
        let audio = run(Mode::Nfm, -300_000.0, &sig);
        let f = dominant_hz(&audio, 12_000.0);
        assert!((f - 800.0).abs() < 30.0, "NFM: {f} Hz");
        let peak = audio.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak > 0.2 && peak < 1.0, "NFM pico {peak}");
    }

    #[test]
    fn wfm_recovers_tone() {
        let sig = signal(400_000.0, 0.5, |t| {
            let phase = 50_000.0 / 1000.0 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin();
            Complex32::from_polar(0.3, phase as f32)
        });
        let audio = run(Mode::Wfm, 400_000.0, &sig);
        let f = dominant_hz(&audio, 48_000.0);
        assert!((f - 1000.0).abs() < 30.0, "WFM: {f} Hz");
    }

    #[test]
    fn usb_and_lsb_pick_their_side() {
        // Un tono 1500 Hz por encima de la portadora: se oye en USB, no en LSB.
        let sig = signal(201_500.0, 0.5, |_| Complex32::new(0.01, 0.0));
        let usb = run(Mode::Usb, 200_000.0, &sig);
        let f = dominant_hz(&usb, 12_000.0);
        assert!((f - 1500.0).abs() < 30.0, "USB: {f} Hz");

        let mut p = DemodParams::new(Mode::Lsb);
        p.offset_hz = 200_000.0;
        let mut lsb_chain = DemodChain::new(RATE, p);
        let mut lsb = Vec::new();
        for block in sig.chunks(24_000) {
            lsb_chain.process(block, &mut lsb);
        }
        let mut p = DemodParams::new(Mode::Usb);
        p.offset_hz = 200_000.0;
        let mut usb_chain = DemodChain::new(RATE, p);
        let mut tmp = Vec::new();
        for block in sig.chunks(24_000) {
            usb_chain.process(block, &mut tmp);
        }
        assert!(
            lsb_chain.level_db() < usb_chain.level_db() - 40.0,
            "LSB debería rechazar el tono"
        );
    }

    #[test]
    fn shifting_the_filter_is_seamless_and_selective() {
        // Tono 1500 Hz por debajo de la portadora, en LSB.
        let sig = signal(198_500.0, 1.0, |_| Complex32::new(0.01, 0.0));
        let mut p = DemodParams::new(Mode::Lsb);
        p.offset_hz = 200_000.0;
        let mut chain = DemodChain::new(RATE, p.clone());
        let mut out = Vec::new();
        for (i, block) in sig.chunks(24_000).enumerate() {
            // A mitad de camino se corre el filtro 200 Hz por bloque; el tono sigue adentro.
            if (50..55).contains(&i) {
                p.low_cut -= 200;
                p.high_cut -= 200;
                chain.update(p.clone());
            }
            chain.process(block, &mut out);
        }
        // Ni cortes ni saltos de volumen: cada ventana de 10 ms mantiene su pico.
        let peak = |w: &[f32]| w.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let steady = peak(&out[5_000..5_800]);
        for w in out[5_800..].as_chunks::<120>().0 {
            let r = peak(w) / steady;
            assert!((0.8..1.2).contains(&r), "salto de nivel: {r}");
        }
        assert!((dominant_hz(&out[8_000..], 12_000.0) - 1500.0).abs() < 30.0);

        // Corrido más allá del tono, lo rechaza.
        let before = chain.level_db();
        (p.low_cut, p.high_cut) = (-4_700, -2_300);
        chain.update(p);
        for block in sig.chunks(24_000) {
            chain.process(block, &mut out);
        }
        assert!(chain.level_db() < before - 40.0, "{}", chain.level_db());
    }

    #[test]
    fn cw_beats_at_700hz() {
        let sig = signal(-50_000.0, 0.5, |_| Complex32::new(0.01, 0.0));
        let audio = run(Mode::Cw, -50_000.0, &sig);
        let f = dominant_hz(&audio, 12_000.0);
        assert!((f - 700.0).abs() < 30.0, "CW: {f} Hz");
    }

    #[test]
    fn squelch_mutes_noise() {
        let sig = signal(100_000.0, 0.2, |_| Complex32::new(0.0001, 0.0));
        let mut p = DemodParams::new(Mode::Nfm);
        p.offset_hz = 100_000.0;
        p.squelch_db = Some(-40.0);
        let mut chain = DemodChain::new(RATE, p);
        let mut out = Vec::new();
        for block in sig.chunks(24_000) {
            chain.process(block, &mut out);
        }
        assert!(out[out.len() / 2..].iter().all(|&x| x == 0.0));
    }
}
