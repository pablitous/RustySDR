//! Protocolo v2 de RustySDR sobre WebSocket (`/api/v2/ws`).
//!
//! - Mensajes de texto: JSON con un campo `type` (ver [`ClientMessage`] y [`ServerMessage`]).
//! - Mensajes binarios: cabecera de 8 bytes ([`FrameHeader`]) seguida del contenido.

use crate::Text;
use crate::config::{Location, ProfileChange, RecordFormat};
use serde::{Deserialize, Serialize};

/// Versión del protocolo; el cliente la envía en `hello`.
pub const PROTOCOL_VERSION: u32 = 2;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello {
        protocol: u32,
        client: String,
        /// Compresiones de audio que entiende, además de `adpcm`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        codecs: Vec<String>,
        /// Idioma de los mensajes del servidor (`es`, `en`); sin él, castellano.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lang: Option<String>,
    },
    /// Cambiar el idioma de los mensajes del servidor.
    SetLang {
        lang: String,
    },
    /// Elegir receptor y perfil (índice dentro del receptor).
    SelectProfile {
        receiver: String,
        profile: usize,
    },
    /// Sintonizar dentro de la banda visible.
    /// Sintonizar dentro de la banda visible. Sin `low_cut`/`high_cut` se usa el filtro por defecto del modo.
    Tune {
        offset_hz: i64,
        mode: String,
        #[serde(default)]
        low_cut: Option<i32>,
        #[serde(default)]
        high_cut: Option<i32>,
    },
    /// Nivel de squelch en dBFS; `null` lo abre.
    /// Con `auto`, el servidor lo mantiene apenas por encima del ruido e ignora `db`.
    SetSquelch {
        #[serde(default)]
        db: Option<f32>,
        #[serde(default)]
        auto: bool,
    },
    /// Reducción de ruido: cuántos dB bajarlo como mucho; `null` la apaga.
    /// Con `auto`, el servidor la ajusta a la señal e ignora `db`.
    SetNoiseReduction {
        #[serde(default)]
        db: Option<f32>,
        #[serde(default)]
        auto: bool,
    },
    /// Encender o apagar el audio (y la demodulación) de este oyente.
    Audio {
        enabled: bool,
    },
    /// Qué canal de tiempo escuchar en la voz digital; `null` = el que hable.
    VoiceSlot {
        slot: Option<u8>,
    },
    /// Ahorro de datos: mandar la cascada solo con el detalle que entra en `width` puntos de
    /// pantalla, que muestran la parte de la banda desde `lo` (0 a 1) y de ancho `span`.
    /// `width` 0 = no mandarla (la página no está a la vista); `null` = completa.
    Waterfall {
        width: Option<u32>,
        #[serde(default)]
        lo: f32,
        #[serde(default = "whole")]
        span: f32,
    },
    /// Volver atrás esa cantidad de segundos; `null` = en vivo.
    Rewind {
        seconds: Option<f64>,
    },
    /// Bajar IQ crudo alrededor de `freq`, con esas muestras por segundo; `null` = parar.
    Iq {
        freq: u64,
        rate: Option<u32>,
    },
    /// Hay alguien usando la página: la visita no está inactiva.
    Active,
    Ping {
        t: f64,
    },
    /// Escribir en el chat. Con sesión iniciada, el nombre es el del usuario.
    Chat {
        name: String,
        text: String,
    },
}

fn whole() -> f32 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Welcome {
        protocol: u32,
        server: String,
        version: String,
        name: String,
        receivers: Vec<ReceiverInfo>,
        modes: Vec<ModeInfo>,
        /// Últimos mensajes del chat; `None` si está apagado.
        #[serde(default)]
        chat: Option<Vec<ChatLine>>,
        /// En qué formato se guardan las grabaciones.
        #[serde(default)]
        record_format: RecordFormat,
        #[serde(default)]
        station: Station,
        /// Quién puede cambiar de perfil; a quien inició sesión le llega siempre `everyone`.
        #[serde(default)]
        profile_change: ProfileChange,
        /// La cascada llega reducida: para que el zoom tenga detalle hay que decir qué se mira.
        #[serde(default)]
        light_waterfall: bool,
        /// Mensaje de bienvenida.
        #[serde(default)]
        greeting: Option<String>,
        /// Ancho máximo del IQ crudo que puede bajar (kHz); 0 = no puede.
        #[serde(default)]
        iq_khz: u32,
    },
    /// Hace falta la contraseña para escuchar; el servidor cierra la conexión.
    Locked,
    /// En `seconds` termina el horario de visitas.
    Closing {
        seconds: u32,
    },
    /// Empieza el IQ crudo pedido, o sigue en otro archivo: `time` es de cuándo es (ms desde 1970).
    IqStart {
        freq: u64,
        rate: u32,
        time: i64,
    },
    /// El IQ crudo terminó sin que se pidiera.
    IqEnd {
        message: String,
    },
    /// Mensaje nuevo en el chat.
    Chat(ChatLine),
    /// Qué escuchan los demás en el mismo receptor: la lista entera, cada vez que cambia. No llega
    /// si está apagado en la configuración.
    Tuned {
        others: Vec<Tuned>,
    },
    /// En `seconds` se cierra la visita por inactividad, si no llega un `active`.
    Idle {
        seconds: u32,
    },
    /// El servidor cierra la conexión y no hay que volver a conectarse solo.
    Goodbye {
        message: String,
        /// Fuera de horario: cuándo vuelve a abrir (ms desde 1970).
        #[serde(default)]
        opens: Option<i64>,
    },
    /// Estado del receptor elegido; llega tras `hello` y tras cada cambio de perfil.
    ReceiverState {
        receiver: String,
        profile: usize,
        center_hz: u64,
        sample_rate: u64,
        fft_size: usize,
        fft_fps: u32,
        /// Rango en dB al que se cuantiza la cascada (0 = `db_min`, 255 = `db_max`).
        db_min: f32,
        db_max: f32,
        /// El perfil pide ajustar el contraste de la cascada automáticamente.
        #[serde(default)]
        waterfall_auto: bool,
        /// Nombre del dispositivo real (por ejemplo "RTL-SDR Blog V4").
        device: String,
        /// Aviso para mostrar al usuario (por ejemplo, que no se encontró el RTL-SDR).
        notice: Option<String>,
    },
    /// Demodulación vigente del oyente.
    DemodState {
        mode: String,
        offset_hz: i64,
        low_cut: i32,
        high_cut: i32,
        squelch_db: Option<f32>,
        squelch_auto: bool,
    },
    /// Cuántos segundos se puede volver atrás, y cuántos se volvió (`None` = en vivo). Llega cada
    /// dos segundos, solo si está prendido en la configuración.
    Rewind {
        available: u32,
        delay: Option<f64>,
    },
    /// El squelch automático cambió de nivel.
    Squelch {
        db: f32,
    },
    /// La reducción de ruido automática cambió de nivel.
    NoiseReduction {
        db: f32,
    },
    /// Formato de los frames de audio que siguen. `codec`: `adpcm` o `pcm16`.
    AudioFormat {
        codec: String,
        sample_rate: u32,
    },
    /// Nivel de la señal sintonizada, en dBFS.
    Smeter {
        db: f32,
    },
    Pong {
        t: f64,
    },
    Error {
        message: String,
    },
    /// Mensaje decodificado en el modo digital del oyente.
    Decoded(Box<Decoded>),
    /// Texto corrido del modo digital del oyente (RTTY, PSK31, NAVTEX): se agrega a lo anterior.
    DecodedText {
        mode: String,
        text: String,
    },
    /// Una llamada de radio digital empezó, cambió o terminó (se reconoce por su `id`).
    Call(CallInfo),
    /// Datos de la FM comercial que se escucha (RDS); `None` si todavía no hay.
    Rds {
        station: Option<RdsInfo>,
    },
    /// Apareció o se perdió una señal de radio digital, con su código de color si tiene y, en TETRA, lo que se sabe
    /// de la celda.
    Signal {
        mode: String,
        on: bool,
        color: Option<u16>,
        cell: Option<Box<CellInfo>>,
    },
    /// Empezó a llegar una imagen (SSTV); sus renglones van en frames [`FrameKind::Image`].
    ImageStart {
        mode: String,
        id: u16,
        format: String,
        width: usize,
        height: usize,
    },
    /// Terminó la imagen `id`. `image` falta si llegó muy poco como para guardarla.
    ImageEnd {
        mode: String,
        id: u16,
        image: Option<ImageInfo>,
    },
    /// Estado del decodificador: `None` si anda, o por qué no puede decodificar.
    DecoderStatus {
        mode: Option<String>,
        problem: Option<String>,
        /// Hay con qué decodificar la voz digital (se configuró codecserver).
        voice: bool,
    },
}

/// De quién es el receptor y dónde está, para mostrarlo.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Station {
    pub callsign: String,
    pub nickname: String,
    pub location: Option<Location>,
}

impl From<&crate::config::ServerConfig> for Station {
    fn from(s: &crate::config::ServerConfig) -> Self {
        Self {
            callsign: s.callsign.clone(),
            nickname: s.nickname.clone(),
            location: s.location.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChatLine {
    /// En milisegundos desde 1970 (UTC).
    pub time: i64,
    pub name: String,
    pub text: String,
    /// Lo escribió un usuario con sesión iniciada.
    pub verified: bool,
    /// Es un aviso de la administración.
    pub notice: bool,
}

/// Una frecuencia que se está escuchando, y cuántos la escuchan.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Tuned {
    pub freq: u64,
    pub mode: String,
    pub count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReceiverInfo {
    pub id: String,
    pub name: String,
    pub profiles: Vec<ProfileInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ProfileInfo {
    pub name: String,
    pub center_hz: u64,
    pub sample_rate: u64,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuning_step: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ModeInfo {
    pub name: String,
    pub low_cut: i32,
    pub high_cut: i32,
    /// `analog` o `digital` (los digitales se decodifican sobre un modo analógico de base).
    #[serde(default = "analog")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underlying: Option<String>,
}

fn analog() -> String {
    "analog".into()
}

/// Una imagen guardada; se baja de `/api/v2/images/<file>`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ImageInfo {
    pub file: String,
    /// Cuándo terminó de llegar, en milisegundos desde 1970 (UTC).
    pub time: i64,
    /// Frecuencia sintonizada, en Hz.
    pub freq: u64,
    /// Formato, como "Martin M1".
    pub format: String,
}

/// Un mensaje decodificado (FT8, FT4, WSPR, APRS…).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Decoded {
    pub mode: String,
    /// Inicio del ciclo (o momento de recepción), en milisegundos desde 1970 (UTC).
    pub time: i64,
    /// Relación señal/ruido y desfase de tiempo (FT8, FT4, WSPR).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dt: Option<f32>,
    /// Corrimiento de la frecuencia durante el mensaje, en Hz por minuto (WSPR).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drift: Option<f32>,
    /// Frecuencia absoluta en Hz.
    pub freq: u64,
    pub msg: String,
    /// El paquete APRS tal como llegó, en formato TNC2: puede traer bytes que no son texto.
    #[serde(skip)]
    pub raw: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callsign: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<String>,
    /// A quién llama (en un QSO) o destinatario de un mensaje APRS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callee: Option<String>,
    /// Posición exacta (APRS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
    /// Símbolo APRS: tabla y código (`/>` = auto).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// Detalle del paquete APRS (tipo, comentario, velocidad, clima…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aprs: Option<serde_json::Value>,
    /// Detalle del mensaje AIS (nombre del barco, tipo, velocidad, rumbo…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ais: Option<serde_json::Value>,
    /// Lo que se sabe de un avión (ADS-B): vuelo, altura, velocidad, rumbo…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adsb: Option<serde_json::Value>,
    /// Detalle de un mensaje ACARS (matrícula, vuelo, tipo…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acars: Option<serde_json::Value>,
    /// Lo que mandó una radiosonda: modelo, altura, temperatura…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sonde: Option<serde_json::Value>,
    /// Lo que se entiende de una trama de LoRa: red, quién, a quién, texto, altura…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lora: Option<serde_json::Value>,
    /// Lo que mandó un sensor (ISM), tal como lo entrega `rtl_433`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ism: Option<serde_json::Value>,
    /// Detalle del mensaje de pager (tipo, función y velocidad); la dirección va en `callee`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pager: Option<serde_json::Value>,
    /// Un aviso ya redactado (DSC, SELCAL, EAS…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<Report>,
}

/// Un aviso: de qué se trata y sus datos, con nombre y valor.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Report {
    pub title: Text,
    pub fields: Vec<(Text, Text)>,
    /// Hay una emergencia.
    #[serde(default)]
    pub alert: bool,
}

/// Una llamada de radio digital (DMR, YSF, D-Star).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct CallInfo {
    pub id: u64,
    pub mode: String,
    /// `voice` o `data`.
    pub kind: String,
    /// Frecuencia absoluta en Hz.
    pub freq: u64,
    /// Canal de tiempo (1 o 2; en TETRA, 1 a 4), si se sabe.
    pub slot: Option<u8>,
    /// Código de color; en NXDN es el RAN; en M17, el CAN, y en P25, el NAC.
    pub color: Option<u16>,
    /// Principio y final, en milisegundos desde 1970; sin final mientras sigue.
    pub start: i64,
    pub end: Option<i64>,
    /// Número o indicativo de quien habla y del destino. Faltan si la llamada se agarró empezada.
    pub from: Option<String>,
    pub to: Option<String>,
    /// El destino es un grupo.
    pub group: Option<bool>,
    /// Nombre que manda la radio de quien habla.
    pub alias: Option<String>,
    /// Repetidor por el que pasa; en P25 y TETRA, la red.
    pub via: Option<String>,
    /// Canal que la red le asignó (NXDN, P25 y TETRA, en el canal de control), y su frecuencia si se sabe.
    pub channel: Option<u16>,
    pub channel_freq: Option<u64>,
    /// Mensaje corto (D-Star, M17 y TETRA).
    pub message: Option<String>,
    /// Aviso que se manda como un número (TETRA): cada red les da su significado.
    pub status: Option<u16>,
    pub encrypted: bool,
    pub emergency: bool,
}

/// La celda de una red TETRA.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct CellInfo {
    /// País y red.
    pub mcc: u16,
    pub mnc: u16,
    /// Zona, y frecuencia del canal de control.
    pub area: Option<u16>,
    pub freq: Option<u64>,
    /// Frecuencias de las celdas vecinas.
    pub neighbors: Vec<u64>,
}

impl CellInfo {
    pub fn network(&self) -> String {
        format!("{:03}-{}", self.mcc, self.mnc)
    }
}

/// Lo que dice de sí misma una FM comercial (RDS).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct RdsInfo {
    /// Código de la radio, en hexadecimal.
    pub pi: String,
    pub name: Option<String>,
    pub text: Option<String>,
    /// Tipo de programa (0 a 31; 0 = no informa).
    pub program: u8,
    /// La radio da información del tránsito, y la está dando ahora.
    pub traffic: bool,
    pub announcement: bool,
}

/// Valores del byte `flags` en los frames de audio.
pub mod audio_flags {
    pub const PCM16: u8 = 0;
    pub const ADPCM: u8 = 1;
    pub const OPUS: u8 = 2;
}

/// Tipo de frame binario (primer byte).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    /// Fila de cascada: `u8` por bin. Con `flags` 1 viene reducida (ver `reduce_row` en rsdr-dsp).
    Waterfall = 0x01,
    /// Audio; el códec va en `flags` (ver [`audio_flags`]).
    Audio = 0x02,
    SecondaryWaterfall = 0x03,
    /// Renglones de una imagen: el primero (u16 LE) y los puntos en RGB. `seq` es la imagen.
    Image = 0x04,
    /// IQ crudo: pares de 16 bits (LE). `flags` 1 = antes se perdió un pedazo.
    Iq = 0x05,
}

/// Cabecera de 8 bytes: tipo, flags, secuencia (u16 LE), marca de tiempo en ms (u32 LE).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub kind: FrameKind,
    pub flags: u8,
    pub seq: u16,
    pub timestamp_ms: u32,
}

impl FrameHeader {
    pub const LEN: usize = 8;

    pub fn encode(&self, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::LEN + payload.len());
        out.push(self.kind as u8);
        out.push(self.flags);
        out.extend_from_slice(&self.seq.to_le_bytes());
        out.extend_from_slice(&self.timestamp_ms.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_message_json() {
        let m: ClientMessage =
            serde_json::from_str(r#"{"type":"select_profile","receiver":"rtl","profile":1}"#)
                .unwrap();
        assert_eq!(
            m,
            ClientMessage::SelectProfile {
                receiver: "rtl".into(),
                profile: 1
            }
        );
    }

    #[test]
    fn tune_without_cuts() {
        let m: ClientMessage =
            serde_json::from_str(r#"{"type":"tune","offset_hz":-1500,"mode":"usb"}"#).unwrap();
        assert_eq!(
            m,
            ClientMessage::Tune {
                offset_hz: -1500,
                mode: "usb".into(),
                low_cut: None,
                high_cut: None
            }
        );
    }

    #[test]
    fn header_layout() {
        let h = FrameHeader {
            kind: FrameKind::Waterfall,
            flags: 0,
            seq: 0x0102,
            timestamp_ms: 7,
        };
        assert_eq!(h.encode(&[9]), vec![1, 0, 2, 1, 7, 0, 0, 0, 9]);
    }
}
