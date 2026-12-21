//! RTL-SDR por USB con `rtl-sdr-rs` (Rust puro). Detecta el RTL-SDR Blog V4 y su upconverter de HF.
//!
//! En Windows hace falta el driver WinUSB (instalado con Zadig); en Linux, las reglas udev
//! y que no esté cargado el módulo `dvb_usb_rtl28xxu`.

use crate::{Complex32, DeviceError, DeviceOptions, SdrDevice, u8_to_iq};
use rsdr_core::{Hz, Text};
use rtl_sdr_rs::{AsyncReadEvent, AsyncReadHandle, DeviceId, RtlSdr, TunerGain};

pub(crate) fn count() -> usize {
    RtlSdr::get_device_count().unwrap_or(0)
}

pub struct RtlSdrDevice {
    selector: String,
    opts: DeviceOptions,
    reader: Option<AsyncReadHandle>,
    pending: Vec<u8>,
    pos: usize,
    label: String,
    center: u32,
    rate: u32,
}

/// La librería usa décimas de dB.
fn tuner_gain(db: Option<f32>) -> TunerGain {
    match db {
        Some(db) => TunerGain::Manual((db * 10.0).round() as i32),
        None => TunerGain::Auto,
    }
}

fn err(e: impl std::fmt::Display) -> DeviceError {
    DeviceError::Device(Text::same(format!("RTL-SDR: {e}")))
}

fn err_text(t: Text) -> DeviceError {
    DeviceError::Device(Text {
        es: format!("RTL-SDR: {}", t.es),
        en: format!("RTL-SDR: {}", t.en),
    })
}

impl RtlSdrDevice {
    /// `selector`: vacío = el primero; un número = índice; otro texto = número de serie.
    pub fn new(selector: &str, opts: DeviceOptions) -> Self {
        Self {
            selector: selector.trim().to_string(),
            opts,
            reader: None,
            pending: Vec::new(),
            pos: 0,
            label: "RTL-SDR".into(),
            center: 0,
            rate: 0,
        }
    }

    fn open(&mut self, center: u32, rate: u32) -> Result<AsyncReadHandle, DeviceError> {
        if count() == 0 {
            return Err(DeviceError::NotFound);
        }
        let mut sdr = if self.selector.is_empty() {
            RtlSdr::open(DeviceId::Index(0))
        } else if let Ok(i) = self.selector.parse::<usize>() {
            RtlSdr::open(DeviceId::Index(i))
        } else {
            RtlSdr::open(DeviceId::Serial(&self.selector))
        }
        .map_err(err)?;

        let tuner = sdr.get_tuner_id().map(str::to_string).unwrap_or_default();
        let blog = sdr.blog_model();
        self.label = match blog {
            rtl_sdr_rs::BlogModel::None => format!("RTL-SDR ({tuner})"),
            model => format!("RTL-SDR Blog {model}"),
        };
        if self.opts.ppm != 0 {
            sdr.set_freq_correction(self.opts.ppm).map_err(err)?;
        }
        sdr.set_sample_rate(rate).map_err(err)?;
        sdr.set_center_freq(center).map_err(err)?;
        sdr.set_tuner_gain(tuner_gain(self.opts.gain_db))
            .map_err(err)?;
        sdr.set_bias_tee(self.opts.bias_tee).map_err(err)?;
        sdr.reset_buffer().map_err(err)?;
        tracing::info!("{} abierto: {} Hz, {} muestras/s", self.label, center, rate);
        sdr.into_async_reader(0, 0).map_err(err)
    }
}

impl SdrDevice for RtlSdrDevice {
    fn name(&self) -> String {
        self.label.clone()
    }

    fn configure(&mut self, center: Hz, sample_rate: Hz) -> Result<(), DeviceError> {
        let center = u32::try_from(center.0).map_err(|_| {
            err_text(rsdr_core::text!(
                "frecuencia fuera de rango",
                "frequency out of range"
            ))
        })?;
        let rate = u32::try_from(sample_rate.0).map_err(|_| {
            err_text(rsdr_core::text!(
                "tasa de muestreo fuera de rango",
                "sample rate out of range"
            ))
        })?;
        match &self.reader {
            None => self.reader = Some(self.open(center, rate)?),
            Some(r) => {
                let ctl = r.control_handle();
                if rate != self.rate {
                    ctl.set_sample_rate(rate).map_err(err)?;
                }
                if center != self.center {
                    ctl.set_center_freq(center).map_err(err)?;
                }
            }
        }
        self.center = center;
        self.rate = rate;
        self.pending.clear();
        self.pos = 0;
        Ok(())
    }

    fn set_gain(&mut self, gain_db: Option<f32>) -> Result<(), DeviceError> {
        if gain_db == self.opts.gain_db {
            return Ok(());
        }
        self.opts.gain_db = gain_db;
        if let Some(r) = &self.reader {
            r.control_handle()
                .set_tuner_gain(tuner_gain(gain_db))
                .map_err(err)?;
        }
        Ok(())
    }

    fn read(&mut self, buf: &mut [Complex32]) -> Result<usize, DeviceError> {
        let reader = self
            .reader
            .as_ref()
            .ok_or_else(|| err_text(rsdr_core::text!("no está abierto", "not open")))?;
        let mut filled = 0;
        while filled < buf.len() {
            if self.pos + 2 > self.pending.len() {
                match reader.recv() {
                    Some(Ok(AsyncReadEvent::Samples { data, .. })) => {
                        self.pending = data;
                        self.pos = 0;
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(err(e)),
                    None => {
                        return Err(err_text(rsdr_core::text!(
                            "se desconectó el dispositivo",
                            "the device was disconnected"
                        )));
                    }
                }
            }
            let avail = (self.pending.len() - self.pos) / 2;
            let n = avail.min(buf.len() - filled);
            u8_to_iq(
                &self.pending[self.pos..self.pos + 2 * n],
                &mut buf[filled..filled + n],
            );
            self.pos += 2 * n;
            filled += n;
        }
        Ok(filled)
    }

    fn stop(&mut self) {
        if let Some(r) = self.reader.take() {
            r.stop();
            tracing::info!("{} liberado (sin oyentes)", self.label);
        }
    }
}

impl Drop for RtlSdrDevice {
    fn drop(&mut self) {
        self.stop();
    }
}
