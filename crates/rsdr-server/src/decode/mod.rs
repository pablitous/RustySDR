//! Modos digitales: se demodulan con un modo analógico de base y un decodificador saca los mensajes.
//!
//! - FT8, FT4, WSPR, JT65, JT9, Q65, FST4, FST4W y MSK144 (sobre USB) usan los programas de WSJT-X (`jt9`, `wsprd`), igual que
//!   OpenWebRX: el audio de cada ciclo UTC se graba en un WAV de 12 kHz y se decodifica al final.
//! - JS8 (sobre USB) va por ciclos como FT8, pero se decodifica acá mismo.
//! - APRS (sobre NFM) se decodifica acá mismo, en Rust: AFSK 1200, AX.25 y APRS.
//! - AIS no usa el audio: decodifica sus dos canales directo del IQ del receptor (el audio que
//!   se escucha es NFM de la frecuencia sintonizada).
//! - ACARS (sobre AM) saca los mensajes de los aviones del audio.
//! - ADS-B (aviones) lee toda la banda del receptor, centrado en 1090 MHz; VDL2, el canal sintonizado; e ISM
//!   (sensores), lo que lo rodea, con el programa `rtl_433`.
//! - Las radiosondas (globos meteorológicos) y las redes de LoRa también salen del canal sintonizado (ver
//!   [`sonde`] y [`lora`]).
//! - Los satélites Meteor-M (LRPT) entregan imágenes, que salen del IQ (ver [`lrpt`]).
//! - El fax meteorológico entrega imágenes, como la SSTV.
//! - CW, RTTY, PSK31/63 y NAVTEX (sobre CW: se sintoniza el centro de la señal y se oye en 700 Hz)
//!   entregan texto corrido.
//! - Los skimmers de CW y RTTY leen a la vez todas las estaciones de alrededor (ver [`skimmer`]).
//! - DMR, YSF y D-Star tampoco usan el audio: del IQ sacan quién habla y a quién. La voz la decodifica un
//!   programa aparte, codecserver (ver [`codec`]).
//! - POCSAG y FLEX (mensajes de pagers) también salen del IQ.
//! - DSC (barcos), SELCAL (aviones), DTMF y cinco tonos (radios) y EAS (emergencias) dan avisos ya
//!   redactados (ver [`report`]).
//! - SSTV (sobre USB, LSB o FM) recibe imágenes, que se guardan en `images/`.
//!
//! Para sumar un modo: una variante en [`DigitalMode`], su fila en [`SPECS`] y su decodificador
//! en [`DigitalMode::start`], o en [`text::decoder`] si es de texto y [`report::decoder`] si da avisos. En la web, su fila en `DIGITAL` (`web/src/tuning.ts`).

pub mod acars;
pub mod adsb;
pub mod afsk;
pub mod ais;
pub mod aprs;
pub mod band;
pub mod codec;
pub mod cw;
pub mod dmr;
pub mod dsc;
pub mod dstar;
pub mod eas;
pub mod fax;
pub mod fec;
pub mod flex;
pub mod fsk;
pub mod hfdl;
pub mod images;
pub mod iq;
pub mod ism;
pub mod js8;
pub mod locator;
pub mod lora;
pub mod lrpt;
pub mod m17;
pub mod navtex;
pub mod nxdn;
pub mod p25;
pub mod pocsag;
pub mod psk;
pub mod report;
pub mod rtty;
pub mod selcal;
pub mod skimmer;
pub mod sonde;
pub mod spots;
pub mod sstv;
pub mod tetra;
pub mod text;
pub mod tone;
pub mod tones;
pub mod uat;
pub mod vdl2;
pub mod voice;
pub mod wsjt;
pub mod ysf;

use crate::ReceiverHandle;
use crate::dsp::DspOutput;
use rsdr_dsp::Mode;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Tono (Hz) en el que el modo CW deja la frecuencia sintonizada.
const CW_TONE: f32 = 700.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DigitalMode {
    Ft8,
    Ft4,
    Wspr,
    /// Los demás de WSJT-X: HF, LF, y MSK144 para reflejos en meteoros.
    Jt65,
    Jt9,
    Q65,
    Fst4,
    Fst4w,
    Msk144,
    /// JS8 (JS8Call): conversaciones por teclado.
    Js8,
    /// APRS: paquetes AX.25 a 1200 baudios.
    Packet,
    /// AIS: barcos, en 161,975 y 162,025 MHz.
    Ais,
    /// ADS-B: aviones, en 1090 MHz.
    Adsb,
    /// VDL modo 2: el ACARS digital, en 136,975 MHz.
    Vdl2,
    /// UAT: aviones en 978 MHz (Estados Unidos).
    Uat,
    /// HFDL: el ACARS de onda corta.
    Hfdl,
    /// Sensores de 433, 868 y 915 MHz, con `rtl_433`.
    Ism,
    /// Radiosondas: globos meteorológicos, de 400 a 406 MHz.
    Sonde,
    /// LoRa: APRS, Meshtastic, MeshCore, LoRaWAN y otras redes.
    Lora,
    /// ACARS: mensajes de los aviones, sobre AM.
    Acars,
    /// RTTY de radioaficionados: 170 Hz, 45,45 baudios.
    Rtty170,
    /// RTTY meteorológico (DWD): 450 Hz, 50 baudios.
    Rtty450,
    /// RTTY de 85 Hz, 50 baudios.
    Rtty85,
    /// Lector de telegrafía.
    CwDecoder,
    /// Todas las estaciones de CW o de RTTY de los alrededores a la vez.
    CwSkimmer,
    RttySkimmer,
    /// PSK31 (BPSK): 31,25 baudios.
    Bpsk31,
    /// PSK63 (BPSK): 62,5 baudios.
    Bpsk63,
    /// NAVTEX y demás SITOR-B: 170 Hz, 100 baudios, con corrección de errores.
    Navtex,
    /// SSTV: imágenes. Uno por cada modo de base, porque depende de la banda.
    SstvUsb,
    SstvLsb,
    SstvFm,
    /// Fax meteorológico.
    Fax,
    /// Satélites meteorológicos Meteor-M (LRPT), en 137 MHz.
    Meteor,
    /// DMR: radio digital de dos canales de tiempo.
    Dmr,
    /// YSF (C4FM de Yaesu).
    Ysf,
    /// NXDN en canales de 6,25 kHz y de 12,5.
    Nxdn,
    Nxdn96,
    /// P25 fase 1: la de policías, bomberos y servicios.
    P25,
    /// TETRA, sin la voz.
    Tetra,
    M17,
    /// D-Star (GMSK de Icom).
    Dstar,
    /// POCSAG y FLEX: mensajes de pagers.
    Pocsag,
    Flex,
    /// DSC: llamadas y alertas de socorro de los barcos, en MF y HF, y en VHF (canal 70).
    Dsc,
    DscVhf,
    /// SELCAL: llamadas a un avión, en VHF (AM) y en HF (USB).
    Selcal,
    SelcalUsb,
    /// Llamadas por tonos en FM: DTMF y las de cinco tonos.
    Tones,
    /// Avisos de emergencia de Estados Unidos y Canadá.
    Eas,
}

/// Lo que distingue a un modo, aparte de su decodificador.
struct Spec {
    mode: DigitalMode,
    name: &'static str,
    label: &'static str,
    /// Modo analógico sobre el que se decodifica.
    underlying: Mode,
    /// Filtro (Hz respecto de la frecuencia de dial).
    passband: (i32, i32),
    /// Duración del ciclo más corto en milisegundos (0 si no va por ciclos).
    interval_ms: u64,
}

const SPECS: [Spec; 50] = {
    use DigitalMode::*;
    const fn spec(
        mode: DigitalMode,
        name: &'static str,
        label: &'static str,
        underlying: Mode,
        passband: (i32, i32),
        interval_ms: u64,
    ) -> Spec {
        Spec {
            mode,
            name,
            label,
            underlying,
            passband,
            interval_ms,
        }
    }
    [
        spec(Ft8, "ft8", "FT8", Mode::Usb, (0, 3000), 15_000),
        spec(Ft4, "ft4", "FT4", Mode::Usb, (0, 3000), 7_500),
        spec(Wspr, "wspr", "WSPR", Mode::Usb, (1350, 1650), 120_000),
        spec(Jt65, "jt65", "JT65", Mode::Usb, (0, 3000), 60_000),
        spec(Jt9, "jt9", "JT9", Mode::Usb, (0, 3000), 60_000),
        spec(Q65, "q65", "Q65", Mode::Usb, (0, 3000), 30_000),
        spec(Fst4, "fst4", "FST4", Mode::Usb, (0, 3000), 15_000),
        spec(Fst4w, "fst4w", "FST4W", Mode::Usb, (1350, 1650), 120_000),
        spec(Msk144, "msk144", "MSK144", Mode::Usb, (0, 3000), 15_000),
        spec(Js8, "js8", "JS8", Mode::Usb, (0, 3000), 15_000),
        spec(Packet, "packet", "APRS", Mode::Nfm, (-6000, 6000), 0),
        spec(Ais, "ais", "AIS", Mode::Nfm, (-6000, 6000), 0),
        spec(Adsb, "adsb", "ADS-B", Mode::Am, (-4000, 4000), 0),
        spec(Uat, "uat", "UAT 978", Mode::Am, (-4000, 4000), 0),
        spec(Vdl2, "vdl2", "VDL2", Mode::Am, (-9_000, 9_000), 0),
        spec(Sonde, "sonde", "Sonde", Mode::Nfm, (-7_500, 7_500), 0),
        spec(Lora, "lora", "LoRa", Mode::Am, (-10_000, 10_000), 0),
        spec(Acars, "acars", "ACARS", Mode::Am, (-4000, 4000), 0),
        spec(Hfdl, "hfdl", "HFDL", Mode::Usb, (200, 2700), 0),
        spec(Ism, "ism", "ISM", Mode::Am, (-10_000, 10_000), 0),
        spec(Rtty170, "rtty170", "RTTY 45/170", Mode::Cw, (-170, 170), 0),
        spec(Rtty450, "rtty450", "RTTY 50/450", Mode::Cw, (-320, 320), 0),
        spec(Rtty85, "rtty85", "RTTY 50/85", Mode::Cw, (-130, 130), 0),
        spec(
            CwDecoder,
            "cwdecoder",
            "CW Decoder",
            Mode::Cw,
            (-100, 100),
            0,
        ),
        spec(
            CwSkimmer,
            "cwskimmer",
            "CW Skimmer",
            Mode::Cw,
            (-250, 250),
            0,
        ),
        spec(
            RttySkimmer,
            "rttyskimmer",
            "RTTY Skimmer",
            Mode::Cw,
            (-250, 250),
            0,
        ),
        spec(Bpsk31, "bpsk31", "PSK31", Mode::Cw, (-80, 80), 0),
        spec(Bpsk63, "bpsk63", "PSK63", Mode::Cw, (-150, 150), 0),
        spec(Navtex, "navtex", "NAVTEX", Mode::Cw, (-200, 200), 0),
        spec(SstvUsb, "sstv", "SSTV USB", Mode::Usb, (700, 2800), 0),
        spec(SstvLsb, "sstvlsb", "SSTV LSB", Mode::Lsb, (-2800, -700), 0),
        spec(SstvFm, "sstvfm", "SSTV FM", Mode::Nfm, (-6000, 6000), 0),
        spec(Fax, "fax", "Fax", Mode::Usb, (900, 2900), 0),
        spec(
            Meteor,
            "meteor",
            "Meteor LRPT",
            Mode::Wfm,
            (-60_000, 60_000),
            0,
        ),
        spec(Dmr, "dmr", "DMR", Mode::Nfm, (-6000, 6000), 0),
        spec(Ysf, "ysf", "YSF", Mode::Nfm, (-6000, 6000), 0),
        spec(M17, "m17", "M17", Mode::Nfm, (-6000, 6000), 0),
        spec(Nxdn, "nxdn", "NXDN", Mode::Nfm, (-3500, 3500), 0),
        spec(Nxdn96, "nxdn96", "NXDN 12.5k", Mode::Nfm, (-6000, 6000), 0),
        spec(P25, "p25", "P25", Mode::Nfm, (-6000, 6000), 0),
        spec(Tetra, "tetra", "TETRA", Mode::Nfm, (-12_500, 12_500), 0),
        spec(Dstar, "dstar", "D-Star", Mode::Nfm, (-4000, 4000), 0),
        spec(Pocsag, "pocsag", "POCSAG", Mode::Nfm, (-7500, 7500), 0),
        spec(Flex, "flex", "FLEX", Mode::Nfm, (-7500, 7500), 0),
        spec(Dsc, "dsc", "DSC HF", Mode::Cw, (-200, 200), 0),
        spec(DscVhf, "dscvhf", "DSC VHF", Mode::Nfm, (-7500, 7500), 0),
        spec(Selcal, "selcal", "SELCAL AM", Mode::Am, (-4000, 4000), 0),
        spec(
            SelcalUsb,
            "selcalusb",
            "SELCAL USB",
            Mode::Usb,
            (200, 1700),
            0,
        ),
        spec(Tones, "tones", "DTMF/ZVEI", Mode::Nfm, (-6000, 6000), 0),
        spec(Eas, "eas", "EAS", Mode::Nfm, (-7500, 7500), 0),
    ]
};

/// Un decodificador en marcha. Deja de trabajar al soltarlo.
pub trait Decoder: Send + Sync {
    /// Si hay que demodular para darle audio, aunque nadie esté escuchando.
    fn needs_audio(&self) -> bool {
        true
    }
    /// Audio demodulado a `wsjt::RATE`, con la frecuencia sintonizada.
    fn audio(&mut self, _pcm: &[i16], _dial: u64) {}
    /// Cambió la frecuencia: lo acumulado era de otra señal.
    fn retune(&mut self) {}
    /// Dónde está sintonizado, respecto del centro del receptor (para los que leen el IQ).
    fn tuned(&mut self, _offset_hz: f64) {}
    /// Si hay que decodificar la voz digital, y de qué canal de tiempo (`None` = el que hable).
    fn voice(&mut self, _on: bool, _slot: Option<u8>) {}
    /// Entrega su propio audio ([`DspOutput::Voice`]) en lugar del demodulado.
    fn has_voice(&self) -> bool {
        false
    }
}

/// Lo que un decodificador puede necesitar para arrancar.
pub struct Context {
    pub rx: Arc<ReceiverHandle>,
    pub tools: Arc<wsjt::Tools>,
    pub images: Arc<images::ImageStore>,
    pub aircraft: Arc<crate::aircraft::AircraftList>,
    /// Dirección de codecserver.
    pub codecserver: Option<String>,
    pub tx: mpsc::Sender<DspOutput>,
}

impl DigitalMode {
    fn spec(self) -> &'static Spec {
        SPECS
            .iter()
            .find(|s| s.mode == self)
            .expect("todos los modos están en SPECS")
    }

    /// Arranca el decodificador, o `None` si falta un programa externo.
    pub fn start(self, ctx: &Context) -> Option<Box<dyn Decoder>> {
        match self {
            _ if self.is_wsjt() => {
                ctx.tools.program(self)?;
                Some(Box::new(wsjt::WsjtDecoder::new(self, ctx)))
            }
            DigitalMode::Js8 => Some(Box::new(js8::Js8Decoder::new(ctx))),
            DigitalMode::Packet => Some(Box::new(aprs::AprsDecoder::new(ctx))),
            DigitalMode::Ais => Some(Box::new(ais::AisDecoder::spawn(&ctx.rx, ctx.tx.clone()))),
            DigitalMode::Acars => Some(Box::new(acars::AcarsDecoder::new(ctx))),
            DigitalMode::Hfdl => Some(Box::new(hfdl::HfdlDecoder::new(ctx))),
            DigitalMode::Vdl2 => Some(Box::new(iq::IqDecoder::spawn(
                ctx,
                self,
                true,
                Box::new(|t| Ok(Box::new(vdl2::Vdl2::new(t)?))),
            ))),
            DigitalMode::Sonde => Some(Box::new(iq::IqDecoder::spawn(
                ctx,
                self,
                true,
                Box::new(|t| Ok(Box::new(sonde::Sonde::new(t)?))),
            ))),
            DigitalMode::Lora => Some(Box::new(iq::IqDecoder::spawn(
                ctx,
                self,
                true,
                Box::new(|t| Ok(Box::new(lora::Lora::new(t)?))),
            ))),
            DigitalMode::Ism => {
                let program = ctx.tools.rtl_433.clone()?;
                Some(Box::new(iq::IqDecoder::spawn(
                    ctx,
                    self,
                    true,
                    Box::new(move |t| Ok(Box::new(ism::Ism::new(t, &program)?))),
                )))
            }
            DigitalMode::Fax => Some(Box::new(fax::FaxDecoder::new(ctx))),
            DigitalMode::Meteor => {
                let store = ctx.images.clone();
                Some(Box::new(iq::IqDecoder::spawn(
                    ctx,
                    self,
                    true,
                    Box::new(move |t| Ok(Box::new(lrpt::Meteor::new(t, store.clone())?))),
                )))
            }
            DigitalMode::Adsb => Some(Box::new(iq::IqDecoder::spawn(
                ctx,
                self,
                false,
                Box::new(|t| Ok(Box::new(adsb::Adsb::new(t)?))),
            ))),
            DigitalMode::Uat => Some(Box::new(iq::IqDecoder::spawn(
                ctx,
                self,
                false,
                Box::new(|t| Ok(Box::new(uat::Uat::new(t)?))),
            ))),
            DigitalMode::CwSkimmer => Some(Box::new(iq::IqDecoder::spawn(
                ctx,
                self,
                true,
                Box::new(|t| Ok(Box::new(skimmer::CwSkimmer::new(t)?))),
            ))),
            DigitalMode::RttySkimmer => Some(Box::new(iq::IqDecoder::spawn(
                ctx,
                self,
                true,
                Box::new(|t| Ok(Box::new(skimmer::RttySkimmer::new(t)?))),
            ))),
            DigitalMode::Dmr => Some(Box::new(voice::VoiceDecoder::spawn(
                ctx,
                self,
                |rate, freq| Box::new(dmr::Dmr::new(rate, freq)),
            ))),
            DigitalMode::Ysf => Some(Box::new(voice::VoiceDecoder::spawn(
                ctx,
                self,
                |rate, freq| Box::new(ysf::Ysf::new(rate, freq)),
            ))),
            DigitalMode::M17 => Some(Box::new(voice::VoiceDecoder::spawn(
                ctx,
                self,
                |rate, freq| Box::new(m17::M17::new(rate, freq)),
            ))),
            DigitalMode::Nxdn => Some(Box::new(voice::VoiceDecoder::spawn(
                ctx,
                self,
                |rate, freq| Box::new(nxdn::Nxdn::new(rate, freq, false)),
            ))),
            DigitalMode::Nxdn96 => Some(Box::new(voice::VoiceDecoder::spawn(
                ctx,
                self,
                |rate, freq| Box::new(nxdn::Nxdn::new(rate, freq, true)),
            ))),
            DigitalMode::P25 => Some(Box::new(voice::VoiceDecoder::spawn(
                ctx,
                self,
                |rate, freq| Box::new(p25::P25::new(rate, freq)),
            ))),
            DigitalMode::Tetra => Some(Box::new(voice::VoiceDecoder::spawn(
                ctx,
                self,
                |rate, freq| Box::new(tetra::Tetra::new(rate, freq)),
            ))),
            DigitalMode::Dstar => Some(Box::new(voice::VoiceDecoder::spawn(
                ctx,
                self,
                |rate, freq| Box::new(dstar::Dstar::new(rate, freq)),
            ))),
            DigitalMode::Pocsag => Some(Box::new(voice::VoiceDecoder::spawn(
                ctx,
                self,
                |rate, freq| Box::new(pocsag::Pocsag::new(rate, freq)),
            ))),
            DigitalMode::Flex => Some(Box::new(voice::VoiceDecoder::spawn(
                ctx,
                self,
                |rate, freq| Box::new(flex::Flex::new(rate, freq)),
            ))),
            DigitalMode::SstvUsb | DigitalMode::SstvLsb | DigitalMode::SstvFm => {
                Some(Box::new(sstv::SstvDecoder::new(self, ctx)))
            }
            _ if self.gives_notices() => {
                let decoder = report::decoder(self, CW_TONE)?;
                Some(Box::new(report::NoticeMode::new(self, decoder, ctx)))
            }
            _ => {
                let decoder = text::decoder(self, CW_TONE)?;
                Some(Box::new(text::TextMode::new(self, decoder, ctx)))
            }
        }
    }

    /// Se decodifica con WSJT-X, por ciclos.
    pub fn is_wsjt(self) -> bool {
        self.interval_ms() > 0 && self != DigitalMode::Js8
    }

    /// Sirve en segundo plano: manda estaciones al mapa o guarda imágenes.
    pub fn works_unattended(self) -> bool {
        self.maps()
            || matches!(
                self,
                Self::SstvUsb | Self::SstvLsb | Self::SstvFm | Self::Fax | Self::Meteor
            )
    }

    /// Sus mensajes pueden traer la posición de la estación.
    pub fn maps(self) -> bool {
        self.interval_ms() > 0
            || matches!(
                self,
                Self::Packet
                    | Self::Ais
                    | Self::Adsb
                    | Self::Uat
                    | Self::Vdl2
                    | Self::Hfdl
                    | Self::Dsc
                    | Self::DscVhf
                    | Self::Sonde
                    | Self::Lora
            )
    }

    /// Entrega texto corrido (los modos sobre CW).
    pub fn gives_text(self) -> bool {
        self.underlying() == Mode::Cw
            && !self.gives_notices()
            && !matches!(self, Self::CwSkimmer | Self::RttySkimmer)
    }

    /// Entrega avisos sueltos ya redactados.
    pub fn gives_notices(self) -> bool {
        matches!(
            self,
            Self::Dsc | Self::DscVhf | Self::Selcal | Self::SelcalUsb | Self::Tones | Self::Eas
        )
    }

    pub fn name(self) -> &'static str {
        self.spec().name
    }

    pub fn label(self) -> &'static str {
        self.spec().label
    }

    pub fn underlying(self) -> Mode {
        self.spec().underlying
    }

    pub fn passband(self) -> (i32, i32) {
        self.spec().passband
    }

    pub fn interval_ms(self) -> u64 {
        self.spec().interval_ms
    }
}

impl std::str::FromStr for DigitalMode {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        if s.eq_ignore_ascii_case("aprs") {
            return Ok(DigitalMode::Packet);
        }
        // Es el mismo código; NAVTEX es su uso más común.
        if s.eq_ignore_ascii_case("sitorb") {
            return Ok(DigitalMode::Navtex);
        }
        SPECS
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(s))
            .map(|m| m.mode)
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
    let digital = SPECS.iter().map(|d| {
        let (low_cut, high_cut) = d.passband;
        rsdr_core::protocol::ModeInfo {
            name: d.name.into(),
            low_cut,
            high_cut,
            kind: "digital".into(),
            underlying: Some(d.underlying.name().into()),
        }
    });
    analog.chain(digital).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_names_round_trip() {
        for s in &SPECS {
            let m: ListenMode = s.name.parse().unwrap();
            assert_eq!((m.digital, m.demod), (Some(s.mode), s.underlying));
            assert_eq!(s.mode.name(), s.name);
        }
    }

    #[test]
    fn modes_on_cw_give_text() {
        for s in &SPECS {
            let text = text::decoder(s.mode, CW_TONE).is_some();
            assert_eq!(text, s.mode.gives_text(), "{}", s.name);
            let notices = report::decoder(s.mode, CW_TONE).is_some();
            assert_eq!(notices, s.mode.gives_notices(), "{}", s.name);
        }
    }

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
