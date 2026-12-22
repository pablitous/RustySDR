//! Drivers de receptores: RTL-SDR por USB (V4 incluido), rtl_tcp por red, cualquiera que tenga SoapySDR y
//! uno simulado.

mod rtl_tcp;
mod rtlsdr;
mod simulated;
pub mod soapy;

pub use num_complex::Complex32;
pub use rtl_tcp::RtlTcpDevice;
pub use rtlsdr::RtlSdrDevice;
pub use simulated::SimulatedDevice;
pub use soapy::SoapyDevice;

use rsdr_core::config::ReceiverConfig;
use rsdr_core::{Hz, Text};
use std::collections::BTreeMap;

#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    #[error(
        "tipo de dispositivo desconocido: {0:?} (usá auto, simulated, rtlsdr, rtlsdr:<índice o serie>, rtl_tcp:<host:puerto> o soapy:<equipo>)"
    )]
    Unknown(String),
    #[error("no se encontró ningún RTL-SDR conectado")]
    NotFound,
    #[error("{0}")]
    Device(Text),
}

impl DeviceError {
    /// El error en todos los idiomas, para mostrarlo en la interfaz.
    pub fn text(&self) -> Text {
        match self {
            DeviceError::Unknown(s) => rsdr_core::text!(
                "tipo de dispositivo desconocido: {s:?} (usá auto, simulated, rtlsdr, rtlsdr:<índice o serie>, rtl_tcp:<host:puerto> o soapy:<equipo>)",
                "unknown device type: {s:?} (use auto, simulated, rtlsdr, rtlsdr:<index or serial>, rtl_tcp:<host:port> or soapy:<device>)"
            ),
            DeviceError::NotFound => rsdr_core::text!(
                "no se encontró ningún RTL-SDR conectado",
                "no RTL-SDR is connected"
            ),
            DeviceError::Device(t) => t.clone(),
        }
    }
}

/// Un receptor que entrega muestras IQ.
///
/// `read` es bloqueante, entrega las muestras a ritmo real y se llama desde un hilo dedicado.
pub trait SdrDevice: Send {
    fn name(&self) -> String;
    /// Arranca (si hace falta) y sintoniza.
    fn configure(&mut self, center: Hz, sample_rate: Hz) -> Result<(), DeviceError>;
    /// Llena `buf` y devuelve cuántas muestras escribió.
    fn read(&mut self, buf: &mut [Complex32]) -> Result<usize, DeviceError>;
    /// Libera el hardware cuando no hay oyentes; `configure` lo vuelve a abrir.
    fn stop(&mut self) {}
    /// Cambia la ganancia (dB; `None` = automática). Se aplica ya o en el próximo `configure`.
    fn set_gain(&mut self, _gain_db: Option<f32>) -> Result<(), DeviceError> {
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct DeviceOptions {
    pub gain_db: Option<f32>,
    pub ppm: i32,
    pub bias_tee: bool,
    /// Lo que sigue es solo para SoapySDR.
    pub antenna: Option<String>,
    pub gains: BTreeMap<String, f32>,
    pub settings: BTreeMap<String, String>,
}

impl From<&ReceiverConfig> for DeviceOptions {
    fn from(r: &ReceiverConfig) -> Self {
        Self {
            gain_db: r.gain,
            ppm: r.ppm,
            bias_tee: r.bias_tee,
            antenna: r.antenna.clone(),
            gains: r.gains.clone(),
            settings: r.settings.clone(),
        }
    }
}

/// Cantidad de RTL-SDR conectados por USB (para la pantalla de configuración).
pub fn rtlsdr_count() -> usize {
    rtlsdr::count()
}

/// Resultado de abrir un dispositivo: el driver y, si `auto` no encontró hardware, un aviso.
pub struct Opened {
    pub device: Box<dyn SdrDevice>,
    pub notice: Option<Text>,
}

/// Abre el dispositivo que indica la configuración (`device = "..."`).
pub fn open(spec: &str, opts: DeviceOptions) -> Result<Opened, DeviceError> {
    let (kind, arg) = spec.split_once(':').unwrap_or((spec, ""));
    let device: Box<dyn SdrDevice> = match kind.trim().to_ascii_lowercase().as_str() {
        "simulated" | "simulado" => Box::new(SimulatedDevice::new()),
        "rtlsdr" | "rtl-sdr" | "rtl_sdr" => Box::new(RtlSdrDevice::new(arg, opts)),
        "rtl_tcp" | "rtltcp" => Box::new(RtlTcpDevice::new(arg, opts)),
        "soapy" | "soapysdr" => Box::new(SoapyDevice::new(arg, opts)),
        "auto" => {
            if rtlsdr::count() > 0 {
                Box::new(RtlSdrDevice::new("", opts))
            } else {
                return Ok(Opened {
                    device: Box::new(SimulatedDevice::new()),
                    notice: Some(rsdr_core::text!(
                        "No se encontró ningún RTL-SDR; uso un receptor simulado.",
                        "No RTL-SDR found; using a simulated receiver."
                    )),
                });
            }
        }
        _ => return Err(DeviceError::Unknown(spec.to_string())),
    };
    Ok(Opened {
        device,
        notice: None,
    })
}

/// Convierte muestras de 8 bits sin signo (formato RTL-SDR) a complejos en −1..1.
pub(crate) fn u8_to_iq(bytes: &[u8], out: &mut [Complex32]) {
    for (o, p) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
        *o = Complex32::new((p[0] as f32 - 127.4) / 128.0, (p[1] as f32 - 127.4) / 128.0);
    }
}
