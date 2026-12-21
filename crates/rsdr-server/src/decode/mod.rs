//! Modos digitales: se demodulan con un modo analógico de base y el audio pasa a un decodificador.
//!
//! - FT8, FT4 y WSPR (sobre USB) usan los programas de WSJT-X (`jt9`, `wsprd`), igual que
//!   OpenWebRX: el audio de cada ciclo UTC se graba en un WAV de 12 kHz y se decodifica al final.
//! - APRS (sobre NFM) se decodifica acá mismo, en Rust: AFSK 1200, AX.25 y APRS.
//! - AIS no usa el audio: decodifica sus dos canales directo del IQ del receptor (el audio que
//!   se escucha es NFM de la frecuencia sintonizada).

pub mod afsk;
pub mod ais;
pub mod aprs;
pub mod band;
pub mod locator;
pub mod spots;
pub mod wsjt;

use rsdr_dsp::Mode;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DigitalMode {
    Ft8,
    Ft4,
    Wspr,
    /// APRS: paquetes AX.25 a 1200 baudios.
    Packet,
    /// AIS: barcos, en 161,975 y 162,025 MHz.
    Ais,
}

impl DigitalMode {
    pub const ALL: [DigitalMode; 5] = [
        DigitalMode::Ft8,
        DigitalMode::Ft4,
        DigitalMode::Wspr,
        DigitalMode::Packet,
        DigitalMode::Ais,
    ];

    /// Se decodifica con WSJT-X, por ciclos.
    pub fn is_wsjt(self) -> bool {
        matches!(
            self,
            DigitalMode::Ft8 | DigitalMode::Ft4 | DigitalMode::Wspr
        )
    }

    pub fn name(self) -> &'static str {
        match self {
            DigitalMode::Ft8 => "ft8",
            DigitalMode::Ft4 => "ft4",
            DigitalMode::Wspr => "wspr",
            DigitalMode::Packet => "packet",
            DigitalMode::Ais => "ais",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DigitalMode::Ft8 => "FT8",
            DigitalMode::Ft4 => "FT4",
            DigitalMode::Wspr => "WSPR",
            DigitalMode::Packet => "APRS",
            DigitalMode::Ais => "AIS",
        }
    }

    /// Modo analógico sobre el que se decodifica.
    pub fn underlying(self) -> Mode {
        match self {
            DigitalMode::Packet | DigitalMode::Ais => Mode::Nfm,
            _ => Mode::Usb,
        }
    }

    /// Filtro (Hz respecto de la frecuencia de dial).
    pub fn passband(self) -> (i32, i32) {
        match self {
            DigitalMode::Wspr => (1350, 1650),
            DigitalMode::Packet | DigitalMode::Ais => Mode::Nfm.default_passband(),
            _ => (0, 3000),
        }
    }

    /// Duración del ciclo en milisegundos (0 si no va por ciclos).
    pub fn interval_ms(self) -> u64 {
        match self {
            DigitalMode::Ft8 => 15_000,
            DigitalMode::Ft4 => 7_500,
            DigitalMode::Wspr => 120_000,
            DigitalMode::Packet | DigitalMode::Ais => 0,
        }
    }
}

impl std::str::FromStr for DigitalMode {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        if s.eq_ignore_ascii_case("aprs") {
            return Ok(DigitalMode::Packet);
        }
        DigitalMode::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(s))
            .ok_or(())
    }
}

/// Modo pedido por el oyente o por un perfil: analógico, o digital sobre uno analógico.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListenMode {
    pub demod: Mode,
    pub digital: Option<DigitalMode>,
}

impl ListenMode {
    pub fn analog(demod: Mode) -> Self {
        Self {
            demod,
            digital: None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self.digital {
            Some(d) => d.name(),
            None => self.demod.name(),
        }
    }

    pub fn passband(&self) -> (i32, i32) {
        match self.digital {
            Some(d) => d.passband(),
            None => self.demod.default_passband(),
        }
    }
}

impl std::str::FromStr for ListenMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        if let Ok(d) = s.parse::<DigitalMode>() {
            return Ok(Self {
                demod: d.underlying(),
                digital: Some(d),
            });
        }
        s.parse::<Mode>().map(Self::analog)
    }
}

/// Todos los modos, para la interfaz.
pub fn mode_list() -> Vec<rsdr_core::protocol::ModeInfo> {
    let analog = Mode::ALL.iter().map(|m| {
        let (low_cut, high_cut) = m.default_passband();
        rsdr_core::protocol::ModeInfo {
            name: m.name().into(),
            low_cut,
            high_cut,
            kind: "analog".into(),
            underlying: None,
        }
    });
    let digital = DigitalMode::ALL.iter().map(|d| {
        let (low_cut, high_cut) = d.passband();
        rsdr_core::protocol::ModeInfo {
            name: d.name().into(),
            low_cut,
            high_cut,
            kind: "digital".into(),
            underlying: Some(d.underlying().name().into()),
        }
    });
    analog.chain(digital).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_modes_exist() {
        for p in rsdr_core::config::default_profiles() {
            assert!(
                p.mode.parse::<ListenMode>().is_ok(),
                "{}: {}",
                p.name,
                p.mode
            );
        }
        let ft8: ListenMode = "FT8".parse().unwrap();
        assert_eq!(
            (ft8.demod, ft8.name(), ft8.passband()),
            (Mode::Usb, "ft8", (0, 3000))
        );
    }
}
