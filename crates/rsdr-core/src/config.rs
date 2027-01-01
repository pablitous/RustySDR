//! Configuración de rsdr: un `config.toml` con valores por defecto sensatos,
//! que las variables de entorno `RSDR_*` pueden pisar (útil en Docker).

use crate::i18n::{Lang, Text};
use crate::{Hz, text};
use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub server: ServerConfig,
    /// Receptores; en el TOML cada uno es una tabla `[[receiver]]`.
    #[serde(rename = "receiver")]
    pub receivers: Vec<ReceiverConfig>,
    /// Decodificadores de modos digitales y mapa.
    pub decoders: DecodersConfig,
    /// Visitantes y chat.
    pub access: AccessConfig,
    /// Reportes a otros sitios.
    pub reports: ReportsConfig,
    /// Equipo de radio que se sintoniza a la par.
    pub rig: RigConfig,
    /// Grabaciones hechas en el servidor. Qué grabar va en cada receptor.
    pub recordings: RecordingsConfig,
    /// Pases de satélites.
    pub satellites: SatellitesConfig,
    pub statistics: StatisticsConfig,
    /// Consultas desde otros programas.
    pub api: ApiConfig,
}

/// La API con claves, y qué se puede consultar.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ApiConfig {
    pub enabled: bool,
    /// Los barcos recibidos por AIS.
    pub ships: bool,
}

/// Qué se oyó y qué escucharon los visitantes, día por día.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct StatisticsConfig {
    pub enabled: bool,
    /// Los visitantes ven las de recepción, y no solo quien inició sesión.
    pub public: bool,
    /// Cuántos días se guardan. 0 = todos.
    pub keep_days: u32,
}

impl Default for StatisticsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            public: false,
            keep_days: 730,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct SatellitesConfig {
    /// Calcular los pases. Hace falta la ubicación del receptor.
    pub enabled: bool,
    /// Recibirlos solo, sin nadie conectado.
    pub receive: bool,
    /// Cambiar de perfil aunque haya gente.
    pub force: bool,
    /// Los pases que no llegan a esta altura sobre el horizonte (grados) no se tienen en cuenta.
    pub min_elevation: u8,
    #[serde(rename = "satellite")]
    pub list: Vec<Satellite>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Satellite {
    pub name: String,
    /// Número del catálogo NORAD.
    pub norad: u32,
    /// Si entra en la recepción automática.
    #[serde(default = "yes")]
    pub receive: bool,
    /// Qué transmite.
    #[serde(default)]
    pub downlinks: Vec<Downlink>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Downlink {
    pub freq: Hz,
    pub mode: String,
}

impl Default for SatellitesConfig {
    fn default() -> Self {
        let satellite = |name: &str, norad, downlinks: &[(u64, &str)]| Satellite {
            name: name.into(),
            norad,
            receive: true,
            downlinks: downlinks
                .iter()
                .map(|(khz, mode)| Downlink {
                    freq: Hz(khz * 1000),
                    mode: (*mode).into(),
                })
                .collect(),
        };
        // Los Meteor cambian de canal cada tanto: se prueban los dos.
        let meteor = [(137_900, "meteor"), (137_100, "meteor")];
        Self {
            enabled: false,
            receive: false,
            force: false,
            min_elevation: 15,
            list: vec![
                satellite("Meteor-M2-3", 57166, &meteor),
                satellite("Meteor-M2-4", 59051, &meteor),
                satellite("ISS", 25544, &[(145_800, "sstvfm"), (145_825, "packet")]),
            ],
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct RecordingsConfig {
    pub format: RecordingFormat,
    /// Megabytes en total: al pasarse se borran las más viejas. 0 = sin límite.
    pub max_mb: u32,
    /// Las pueden escuchar los visitantes, y no solo quien inició sesión.
    pub public: bool,
}

impl Default for RecordingsConfig {
    fn default() -> Self {
        Self {
            format: RecordingFormat::Opus,
            max_mb: 2000,
            public: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RecordingFormat {
    #[default]
    Opus,
    Wav,
}

/// Algo para grabar solo.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RecordingTask {
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub freq: Hz,
    #[serde(default = "default_mode")]
    pub mode: String,
    /// Horario UTC, `HH:MM`. Si las dos horas son iguales, todo el día; si `to` es menor que
    /// `from`, pasa la medianoche.
    #[serde(default = "midnight")]
    pub from: String,
    #[serde(default = "midnight")]
    pub to: String,
    /// En qué días empieza. Vacío = todos.
    #[serde(default)]
    pub days: Vec<Day>,
    /// Una sola vez, en esa fecha (`2026-12-24`). Pisa a `days`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// Solo mientras hay señal, con un archivo por conversación.
    #[serde(default = "yes")]
    pub on_signal: bool,
    /// Cambiar de perfil aunque haya gente escuchando otro.
    #[serde(default)]
    pub force: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Day {
    const WEEK: [Self; 7] = [
        Self::Mon,
        Self::Tue,
        Self::Wed,
        Self::Thu,
        Self::Fri,
        Self::Sat,
        Self::Sun,
    ];

    /// De un día contado desde 1970, que empezó un jueves.
    fn of(day: i64) -> Self {
        Self::WEEK[(day + 3).rem_euclid(7) as usize]
    }
}

/// Días desde 1970 de una fecha `AAAA-MM-DD`.
fn parse_date(s: &str) -> Option<i64> {
    let mut parts = s.split('-');
    let mut num = |len: usize| {
        let p = parts.next()?;
        (p.len() == len && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse::<i64>().ok())
            .flatten()
    };
    let (year, m, d) = (num(4)?, num(2)?, num(2)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match m {
        2 => 28 + i64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    if parts.next().is_some() || !(1..=last).contains(&d) || year < 1970 {
        return None;
    }
    // Algoritmo de Howard Hinnant.
    let y = year - i64::from(m <= 2);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let yoe = y.rem_euclid(400);
    Some(y.div_euclid(400) * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}

impl RecordingTask {
    /// Desde y hasta cuándo (ms desde 1970): la vez en curso o, si no, la próxima.
    pub fn next(&self, now_ms: i64) -> Option<(i64, i64)> {
        let from = i64::from(minute_of_day(&self.from)?) * 60_000;
        let mut to = i64::from(minute_of_day(&self.to)?) * 60_000;
        if to <= from {
            to += DAY_MS;
        }
        let today = now_ms.div_euclid(DAY_MS);
        let days = match &self.date {
            Some(d) => {
                let d = parse_date(d)?;
                d..=d
            }
            // La que empezó ayer puede seguir.
            None => today - 1..=today + 7,
        };
        let chosen = |d: &i64| {
            self.date.is_some() || self.days.is_empty() || self.days.contains(&Day::of(*d))
        };
        days.filter(chosen)
            .map(|d| (d * DAY_MS + from, d * DAY_MS + to))
            .find(|(_, end)| *end > now_ms)
    }

    pub fn active(&self, now_ms: i64) -> bool {
        self.enabled && self.next(now_ms).is_some_and(|(start, _)| start <= now_ms)
    }

    /// Está siempre, sin horario.
    pub fn always(&self) -> bool {
        self.from == self.to && self.days.is_empty() && self.date.is_none()
    }
}

/// Un equipo de radio controlado con Hamlib, a través de su programa `rigctld`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct RigConfig {
    pub enabled: bool,
    /// Dirección de `rigctld` (`equipo:puerto`).
    pub server: String,
}

impl Default for RigConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server: "localhost:4532".into(),
        }
    }
}

/// Reportes de lo que se decodifica. Todo apagado hasta que lo prenda quien opera el receptor.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ReportsConfig {
    /// Indicativo con el que se reporta.
    pub callsign: String,
    /// Locator (`GF05` o `GF05te`). Vacío = el de la ubicación del receptor.
    pub locator: String,
    /// Descripción de la antena, que PSKReporter muestra en su mapa.
    pub antenna: String,
    pub pskreporter: bool,
    pub wsprnet: bool,
    pub aprs: AprsConfig,
    pub mqtt: MqttConfig,
}

/// iGate de solo recepción: los paquetes APRS recibidos pasan a APRS-IS.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AprsConfig {
    pub enabled: bool,
    /// Indicativo con su número (`N0CALL-10`). Vacío = el de los reportes.
    pub callsign: String,
    /// El código de APRS-IS que corresponde a ese indicativo.
    pub passcode: String,
    pub server: String,
    /// Publicar dónde está el receptor, para que aparezca en el mapa de APRS.
    pub beacon: bool,
}

impl Default for AprsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            callsign: String::new(),
            passcode: String::new(),
            server: "rotate.aprs2.net:14580".into(),
            beacon: false,
        }
    }
}

/// Publica cada mensaje decodificado en un servidor MQTT, en `<topic>/<modo>`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct MqttConfig {
    pub enabled: bool,
    pub server: String,
    pub user: String,
    pub password: String,
    pub topic: String,
}

impl Default for MqttConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server: "localhost:1883".into(),
            user: String::new(),
            password: String::new(),
            topic: "rustysdr".into(),
        }
    }
}

/// Tiene forma de indicativo: letras y números, y puede llevar `/` o un número tras un guion.
fn looks_like_callsign(s: &str) -> bool {
    (3..=12).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'/' || b == b'-')
        && s.bytes().any(|b| b.is_ascii_digit())
        && s.bytes().any(|b| b.is_ascii_alphabetic())
}

fn looks_like_locator(s: &str) -> bool {
    let b = s.as_bytes();
    let field = |c: &u8| (b'A'..=b'R').contains(&c.to_ascii_uppercase());
    let sub = |c: &u8| (b'A'..=b'X').contains(&c.to_ascii_uppercase());
    matches!(b.len(), 4 | 6)
        && b[..2].iter().all(field)
        && b[2..4].iter().all(u8::is_ascii_digit)
        && b[4..].iter().all(sub)
}

/// `equipo:puerto`.
fn looks_like_server(s: &str) -> bool {
    s.rsplit_once(':').is_some_and(|(host, port)| {
        !host.is_empty()
            && !s.contains(char::is_whitespace)
            && !host.contains('/')
            && port.parse::<u16>().is_ok_and(|p| p > 0)
    })
}

/// Límites para los visitantes. En los números, 0 = sin límite; no alcanzan a quien inició sesión.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AccessConfig {
    /// Visitantes conectados a la vez, en total y desde una misma dirección.
    pub max_clients: u32,
    pub max_per_ip: u32,
    /// Minutos sin tocar nada hasta que se cierra la visita. Desde la misma computadora no se aplica.
    pub idle_minutes: u32,
    /// Minutos que dura cada visita.
    pub session_minutes: u32,
    /// Chat entre los conectados.
    pub chat: bool,
    /// Mostrarles a los conectados en qué frecuencia escuchan los demás, sin decir quién es cada uno.
    pub show_tuning: bool,
    /// Hay un proxy inverso adelante: la dirección del visitante es la que informa el proxy
    /// (`X-Forwarded-For`). Sin proxy tiene que quedar apagado, porque cualquiera podría inventarla.
    pub trust_proxy: bool,
    /// Quién puede cambiar el perfil del receptor, que es el mismo para todos.
    pub profile_change: ProfileChange,
    /// Volver al primer perfil cuando se van todos.
    pub reset_profile: bool,
    /// Contraseña para escuchar. Vacía = puede entrar cualquiera.
    pub password: String,
    /// Recibir visitas solo en un horario (UTC, `HH:MM`). Si las dos horas son iguales, todo el día.
    pub hours: bool,
    pub hours_from: String,
    pub hours_to: String,
    /// Calidad de la cascada que se les manda.
    pub waterfall: VisitorWaterfall,
    /// Mensaje que ve quien entra.
    pub welcome: String,
}

/// Quién puede cambiar de perfil. Quien inició sesión, siempre.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProfileChange {
    #[default]
    Everyone,
    /// Los visitantes, solo si no hay nadie más en ese receptor.
    Alone,
    /// Solo con sesión iniciada.
    Users,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VisitorWaterfall {
    #[default]
    Full,
    Reduced,
    Minimal,
}

impl VisitorWaterfall {
    /// Máximo de puntos del ancho de la pantalla y de filas por segundo.
    pub fn limits(self) -> Option<(u32, u32)> {
        match self {
            Self::Full => None,
            Self::Reduced => Some((1200, 12)),
            Self::Minimal => Some((512, 5)),
        }
    }
}

const DAY_MS: i64 = 24 * 60 * 60_000;

impl AccessConfig {
    /// Si a esa hora (ms desde 1970) se reciben visitas.
    pub fn open_at(&self, now_ms: i64) -> bool {
        let minute = (now_ms.rem_euclid(DAY_MS) / 60_000) as u32;
        !self.hours || covers(&self.hours_from, &self.hours_to, minute)
    }

    /// Milisegundos hasta el próximo cierre; `None` si no cierra.
    pub fn closes_in(&self, now_ms: i64) -> Option<i64> {
        (self.hours && self.hours_from != self.hours_to).then(|| until(&self.hours_to, now_ms))
    }

    /// Cuándo vuelve a abrir (ms desde 1970).
    pub fn opens_at(&self, now_ms: i64) -> i64 {
        now_ms + until(&self.hours_from, now_ms)
    }
}

/// Milisegundos hasta la próxima vez que sean las `time` (UTC).
fn until(time: &str, now_ms: i64) -> i64 {
    let at = i64::from(minute_of_day(time).unwrap_or(0)) * 60_000;
    match (at - now_ms).rem_euclid(DAY_MS) {
        0 => DAY_MS,
        left => left,
    }
}

impl Default for AccessConfig {
    fn default() -> Self {
        Self {
            max_clients: 20,
            max_per_ip: 0,
            idle_minutes: 15,
            session_minutes: 0,
            chat: true,
            show_tuning: true,
            trust_proxy: false,
            profile_change: ProfileChange::Everyone,
            reset_profile: false,
            password: String::new(),
            hours: false,
            hours_from: "10:00".into(),
            hours_to: "22:00".into(),
            waterfall: VisitorWaterfall::Full,
            welcome: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct DecodersConfig {
    /// Carpeta donde están `jt9` y `wsprd` (WSJT-X). Vacío = buscar en el PATH y en las
    /// carpetas habituales de instalación de WSJT-X.
    pub wsjt_path: Option<String>,
    /// Carpeta donde está `rtl_433` (sensores, modo ISM). Vacío = buscarlo en el PATH.
    pub rtl_433_path: Option<String>,
    /// Profundidad de decodificación de WSJT-X (1 = rápida, 3 = la que más decodifica).
    pub decoding_depth: u8,
    /// Dirección (`equipo` o `equipo:puerto`) de codecserver, que decodifica la voz digital.
    /// Sin valor, la voz no se decodifica.
    pub codecserver: Option<String>,
    /// Horas que el mapa recuerda las estaciones.
    pub map_hours: u32,
    /// El mapa de fondo de quien no eligió otro.
    pub map_style: MapStyle,
    /// Claves de CARTO y de Stadia Maps: sin ellas, sus mapas no se pueden elegir. Van en la dirección de cada
    /// imagen: las ve cualquiera que abra el mapa.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub carto_key: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub stadia_key: String,
}

/// Mapas de fondo. Las direcciones están en `web/src/map/tiles.ts`.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MapStyle {
    #[default]
    Osm,
    Opentopo,
    EsriTopo,
    EsriStreet,
    EsriImagery,
    EsriNatgeo,
    EsriGray,
    CartoPositron,
    CartoDark,
    CartoVoyager,
    StadiaAlidade,
    StadiaDark,
}

impl Default for DecodersConfig {
    fn default() -> Self {
        Self {
            wsjt_path: None,
            rtl_433_path: None,
            codecserver: None,
            decoding_depth: 3,
            map_hours: 24,
            map_style: MapStyle::Osm,
            carto_key: String::new(),
            stadia_key: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// Dirección de escucha. En escritorio se usa 127.0.0.1.
    pub bind: String,
    pub port: u16,
    /// Nombre público del receptor.
    pub name: String,
    /// Señal distintiva o licencia de quien tiene el receptor. Se muestra a los visitantes.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub callsign: String,
    /// Su nombre o apodo. También se muestra.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub nickname: String,
    pub location: Option<Location>,
    /// Servicio para buscar direcciones y ciudades al configurar la ubicación, compatible con
    /// Nominatim. Lo consulta el navegador de quien configura. Vacío = ninguno.
    pub geocoder: String,
    /// Puntos de la FFT de la cascada (potencia de dos).
    pub fft_size: usize,
    /// Filas de cascada por segundo.
    pub fft_fps: u32,
    /// Mantener el protocolo WebSocket de OpenWebRX+ en `/ws/`.
    pub legacy_protocol: bool,
    /// Idioma de la interfaz para quien entra por primera vez (`es`, `en`); sin valor, el del
    /// navegador. Cada visitante lo puede cambiar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<Lang>,
    /// En qué formato se descargan las grabaciones (REC).
    pub record_format: RecordFormat,
    /// Compresión del audio que se manda a los navegadores.
    pub audio_codec: AudioCodec,
    /// Calidad de Opus.
    pub audio_quality: AudioQuality,
    /// Memoria para volver atrás en el tiempo, en megabytes por receptor. 0 = apagado.
    pub rewind_mb: u32,
    /// Ancho máximo, en kHz, del IQ crudo que se puede bajar para analizarlo con otro programa. 0 = apagado.
    pub iq_khz: u32,
    /// Lo pueden bajar los visitantes, y no solo quien inició sesión.
    pub iq_public: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AudioCodec {
    /// Simple y liviano para el servidor: 48 kbit/s (192 en FM comercial).
    #[default]
    Adpcm,
    /// Suena mejor con menos datos; ocupa algo más de procesador por oyente.
    Opus,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AudioQuality {
    Low,
    #[default]
    Normal,
    High,
}

/// Formato de las grabaciones. Las arma el navegador de quien escucha.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RecordFormat {
    #[default]
    Wav,
    Mp3,
    Flac,
    Opus,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub lat: f64,
    pub lon: f64,
    /// Ciudad, provincia y país, como se muestran.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub place: String,
    /// Metros sobre el nivel del mar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub altitude_m: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReceiverConfig {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Un receptor deshabilitado queda en la configuración pero no se abre.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// `auto`, `simulated`, `rtlsdr`, `soapy:<args>`, `rtl_tcp:<host:port>`.
    #[serde(default = "default_device")]
    pub device: String,
    /// Ganancia en dB; sin valor = automática.
    #[serde(default)]
    pub gain: Option<f32>,
    /// Corrección del oscilador en partes por millón.
    #[serde(default)]
    pub ppm: i32,
    /// Alimentar el LNA o la antena activa por el coaxial (RTL-SDR Blog V3/V4).
    #[serde(default)]
    pub bias_tee: bool,
    /// Entrada de antena, en los equipos de SoapySDR que tienen varias.
    #[serde(default)]
    pub antenna: Option<String>,
    /// Ganancia de cada etapa (dB), en los equipos de SoapySDR. Pisa a `gain`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gains: BTreeMap<String, f32>,
    /// Opciones propias del equipo, como las llama su módulo de SoapySDR.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, String>,
    /// Qué decodificar cuando no hay nadie conectado.
    #[serde(default)]
    pub background: Background,
    /// Qué grabar, y cuándo.
    #[serde(default, rename = "recording")]
    pub recordings: Vec<RecordingTask>,
    #[serde(default, rename = "profile")]
    pub profiles: Vec<Profile>,
}

/// Decodificación en segundo plano: mientras nadie usa el receptor, recorre estos perfiles y
/// manda las estaciones al mapa.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Background {
    pub enabled: bool,
    /// Cada cuántos minutos se pasa al siguiente, si hay varios a la misma hora.
    pub minutes: u32,
    #[serde(rename = "slot")]
    pub slots: Vec<BackgroundSlot>,
}

impl Default for Background {
    fn default() -> Self {
        Self {
            enabled: false,
            minutes: 10,
            slots: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BackgroundSlot {
    /// Nombre de un perfil del receptor.
    pub profile: String,
    /// Horario UTC, `HH:MM`. Si las dos horas son iguales, todo el día; si `to` es menor que
    /// `from`, pasa la medianoche.
    #[serde(default = "midnight")]
    pub from: String,
    #[serde(default = "midnight")]
    pub to: String,
    /// Decodificar también los demás modos digitales de la banda que entran en el perfil.
    #[serde(default = "yes")]
    pub whole_band: bool,
}

fn midnight() -> String {
    "00:00".into()
}

/// Minuto del día de una hora `HH:MM`.
fn minute_of_day(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    let two = |t: &str| (t.len() == 2).then(|| t.parse::<u8>().ok()).flatten();
    let (h, m) = (two(h)?, two(m)?);
    (h < 24 && m < 60).then_some(u32::from(h) * 60 + u32::from(m))
}

/// Si ese minuto del día está entre las dos horas. Iguales, es todo el día; si `to` es menor que
/// `from`, pasa la medianoche.
fn covers(from: &str, to: &str, minute: u32) -> bool {
    let (Some(a), Some(b)) = (minute_of_day(from), minute_of_day(to)) else {
        return false;
    };
    if a < b {
        (a..b).contains(&minute)
    } else {
        a == b || minute >= a || minute < b
    }
}

impl Background {
    /// Lo que toca escuchar en ese minuto del día (UTC).
    pub fn at(&self, minute: u32) -> Option<&BackgroundSlot> {
        if !self.enabled {
            return None;
        }
        let now: Vec<_> = self
            .slots
            .iter()
            .filter(|s| covers(&s.from, &s.to, minute))
            .collect();
        let turn = (minute / self.minutes.max(1)) as usize;
        now.get(turn % now.len().max(1)).copied()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub center: Hz,
    #[serde(default = "default_sample_rate")]
    pub sample_rate: Hz,
    /// Modo inicial al elegir el perfil.
    #[serde(default = "default_mode")]
    pub mode: String,
    /// Frecuencia que se sintoniza al elegir el perfil (por defecto, el centro).
    #[serde(default)]
    pub start_freq: Option<Hz>,
    /// Paso de sintonía en Hz (por defecto depende del modo).
    #[serde(default)]
    pub tuning_step: Option<u32>,
    /// Ganancia propia del perfil (`"auto"` o dB); sin valor, la del receptor.
    #[serde(default)]
    pub gain: Option<Gain>,
    /// Niveles de la cascada en dBFS (sin valor: -105 y -15).
    #[serde(default)]
    pub waterfall_min: Option<f32>,
    #[serde(default)]
    pub waterfall_max: Option<f32>,
    /// Ajustar el contraste de la cascada solo al abrir el perfil.
    #[serde(default)]
    pub waterfall_auto: bool,
    /// Squelch al elegir el perfil, en dBFS (sin valor: abierto).
    #[serde(default)]
    pub squelch: Option<f32>,
}

/// Ganancia de un perfil: automática (AGC del sintonizador) o fija en dB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gain {
    Auto,
    Db(f32),
}

impl Gain {
    /// En dB; `None` = automática.
    pub fn db(self) -> Option<f32> {
        match self {
            Gain::Auto => None,
            Gain::Db(d) => Some(d),
        }
    }
}

impl Serialize for Gain {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Gain::Auto => s.serialize_str("auto"),
            Gain::Db(d) => s.serialize_f32(*d),
        }
    }
}

impl<'de> Deserialize<'de> for Gain {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Num(f64),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Num(n) => Ok(Gain::Db(n as f32)),
            Raw::Text(t) if t.eq_ignore_ascii_case("auto") => Ok(Gain::Auto),
            Raw::Text(t) => Err(serde::de::Error::custom(format!(
                "ganancia inválida: {t:?} (usá \"auto\" o un número en dB)"
            ))),
        }
    }
}

/// Parte del ancho de un perfil que se aprovecha.
pub const USABLE: f64 = 0.95;

/// Niveles por defecto de la cascada (dBFS).
pub const WATERFALL_MIN: f32 = -105.0;
pub const WATERFALL_MAX: f32 = -15.0;

impl Profile {
    /// Si esa frecuencia se recibe con este perfil: los bordes llegan atenuados.
    pub fn reaches(&self, freq: Hz) -> bool {
        freq.0.abs_diff(self.center.0) as f64 <= self.sample_rate.0 as f64 / 2.0 * USABLE
    }

    /// Ganancia efectiva: la del perfil o, si no tiene, la del receptor.
    pub fn effective_gain(&self, receiver: &ReceiverConfig) -> Option<f32> {
        match self.gain {
            Some(g) => g.db(),
            None => receiver.gain,
        }
    }

    pub fn waterfall_levels(&self) -> (f32, f32) {
        (
            self.waterfall_min.unwrap_or(WATERFALL_MIN),
            self.waterfall_max.unwrap_or(WATERFALL_MAX),
        )
    }
}

fn yes() -> bool {
    true
}
fn default_device() -> String {
    "auto".into()
}
fn default_sample_rate() -> Hz {
    Hz(2_400_000)
}
fn default_mode() -> String {
    "nfm".into()
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: "0.0.0.0".into(),
            port: 8073,
            name: "RustySDR".into(),
            callsign: String::new(),
            nickname: String::new(),
            location: None,
            geocoder: "https://nominatim.openstreetmap.org".into(),
            fft_size: 16384,
            fft_fps: 25,
            legacy_protocol: true,
            language: None,
            record_format: RecordFormat::default(),
            audio_codec: AudioCodec::default(),
            audio_quality: AudioQuality::default(),
            rewind_mb: 0,
            iq_khz: 0,
            iq_public: false,
        }
    }
}

/// Perfiles por defecto: bandas de radioaficionados de la Región 2 (América), radiodifusión,
/// aviación y servicios con modos digitales. Pensados para un RTL-SDR (V4 incluido, que recibe HF
/// directo). FT8, FT4, WSPR (con WSJT-X), APRS, AIS, ADS-B y demás se decodifican.
pub fn default_profiles() -> Vec<Profile> {
    default_profiles_in(Lang::Es)
}

/// Los perfiles por defecto con los nombres en `lang` (las bandas en metros no cambian).
pub fn default_profiles_in(lang: Lang) -> Vec<Profile> {
    let mut list = spanish_profiles();
    if lang == Lang::En {
        for p in &mut list {
            p.name = english_name(&p.name).into();
        }
    }
    list
}

/// Nombre en inglés de un perfil por defecto; el mismo si no cambia.
fn english_name(name: &str) -> &str {
    match name {
        "FM comercial" => "FM broadcast",
        "Onda media (AM)" => "Medium wave (AM)",
        "Banda aérea" => "Airband",
        "11 m (Banda Ciudadana)" => "11 m (Citizens Band)",
        "AIS (barcos)" => "AIS (ships)",
        "ADS-B (aviones)" => "ADS-B (aircraft)",
        "ACARS (aviones)" => "ACARS (aircraft)",
        "VDL2 (aviones)" => "VDL2 (aircraft)",
        "HFDL (aviones)" => "HFDL (aircraft)",
        "DSC onda corta (barcos)" => "HF DSC (ships)",
        "DSC VHF (barcos)" => "VHF DSC (ships)",
        "Satélites Meteor" => "Meteor satellites",
        "Radiosondas (globos)" => "Radiosondes (balloons)",
        "Sensores 433 MHz" => "433 MHz sensors",
        "Onda corta 49 m" => "49 m shortwave",
        "Onda corta 31 m" => "31 m shortwave",
        "Onda corta 120 m" => "120 m shortwave",
        "Onda corta 90 m" => "90 m shortwave",
        "Onda corta 75 m" => "75 m shortwave",
        "Onda corta 60 m" => "60 m shortwave",
        "Onda corta 41 m" => "41 m shortwave",
        "Onda corta 25 m" => "25 m shortwave",
        "Onda corta 22 m" => "22 m shortwave",
        "Onda corta 19 m" => "19 m shortwave",
        "Onda corta 16 m" => "16 m shortwave",
        "Onda corta 15 m" => "15 m shortwave",
        "Onda corta 13 m" => "13 m shortwave",
        "Onda corta 11 m" => "11 m shortwave",
        "NAVTEX (avisos a barcos)" => "NAVTEX (ship warnings)",
        "Fax meteorológico" => "Weather fax",
        "VHF marina" => "Marine VHF",
        "Handys FRS / GMRS" => "FRS / GMRS radios",
        "Sensores 915 MHz" => "915 MHz sensors",
        "Pagers 930 MHz" => "930 MHz pagers",
        _ => name,
    }
}

/// Los que aparecieron desde la versión que empezó a agregarlos sola: a una instalación anterior le
/// faltan estos, y cualquier otro que no tenga es porque lo borraron. Los nuevos se suman acá.
const FIRST_ADDED: [&str; 37] = [
    "Onda corta 120 m",
    "Onda corta 90 m",
    "Onda corta 75 m",
    "Onda corta 60 m",
    "Onda corta 41 m",
    "Onda corta 25 m",
    "Onda corta 22 m",
    "Onda corta 19 m",
    "Onda corta 16 m",
    "Onda corta 15 m",
    "Onda corta 13 m",
    "Onda corta 11 m",
    "Onda corta 49 m",
    "Onda corta 31 m",
    "CW 40 m",
    "FT8 30 m",
    "FT8 6 m",
    "WSPR 40 m",
    "JS8 40 m",
    "SSTV 20 m",
    "NAVTEX (avisos a barcos)",
    "Fax meteorológico",
    "VHF marina",
    "DMR 70 cm",
    "Handys FRS / GMRS",
    "Sensores 433 MHz",
    "Sensores 915 MHz",
    "Pagers 930 MHz",
    "ACARS (aviones)",
    "VDL2 (aviones)",
    "ADS-B (aviones)",
    "HFDL (aviones)",
    "DSC onda corta (barcos)",
    "DSC VHF (barcos)",
    "Satélites Meteor",
    "Radiosondas (globos)",
    "LoRa 33 cm (Meshtastic)",
];

/// Los perfiles por defecto que ya conocía una instalación que no los anotaba.
pub fn old_default_names() -> Vec<String> {
    let mut names = default_names();
    names.retain(|n| !FIRST_ADDED.contains(&n.as_str()));
    names
}

/// Nombres (en castellano) de todos los perfiles por defecto.
pub fn default_names() -> Vec<String> {
    spanish_profiles().into_iter().map(|p| p.name).collect()
}

fn spanish_profiles() -> Vec<Profile> {
    const K: u64 = 1_000;
    const M: u64 = 1_000_000;
    let p =
        |name: &str, center: u64, rate: u64, mode: &str, start: Option<u64>, step: Option<u32>| {
            Profile {
                name: name.into(),
                center: Hz(center),
                sample_rate: Hz(rate),
                mode: mode.into(),
                start_freq: start.map(Hz),
                tuning_step: step,
                gain: None,
                waterfall_min: None,
                waterfall_max: None,
                waterfall_auto: true,
                squelch: None,
            }
        };
    let narrow = 1_024 * K;
    let wide = 2_400 * K;
    vec![
        // Radiodifusión y VHF
        p("FM comercial", 98 * M, wide, "wfm", None, None),
        p(
            "Onda media (AM)",
            1_100 * K,
            narrow,
            "am",
            None,
            Some(10_000),
        ),
        // Onda corta: las bandas de radiodifusión enteras entran en 1 MHz
        p(
            "Onda corta 120 m",
            2400 * K,
            narrow,
            "am",
            None,
            Some(5_000),
        ),
        p("Onda corta 90 m", 3300 * K, narrow, "am", None, Some(5_000)),
        p("Onda corta 75 m", 3950 * K, narrow, "am", None, Some(5_000)),
        p("Onda corta 60 m", 4905 * K, narrow, "am", None, Some(5_000)),
        p("Onda corta 49 m", 6100 * K, narrow, "am", None, Some(5_000)),
        p("Onda corta 41 m", 7325 * K, narrow, "am", None, Some(5_000)),
        p("Onda corta 31 m", 9650 * K, narrow, "am", None, Some(5_000)),
        p(
            "Onda corta 25 m",
            11850 * K,
            narrow,
            "am",
            None,
            Some(5_000),
        ),
        p(
            "Onda corta 22 m",
            13720 * K,
            narrow,
            "am",
            None,
            Some(5_000),
        ),
        p(
            "Onda corta 19 m",
            15450 * K,
            narrow,
            "am",
            None,
            Some(5_000),
        ),
        p(
            "Onda corta 16 m",
            17690 * K,
            narrow,
            "am",
            None,
            Some(5_000),
        ),
        p(
            "Onda corta 15 m",
            18960 * K,
            narrow,
            "am",
            None,
            Some(5_000),
        ),
        p(
            "Onda corta 13 m",
            21650 * K,
            narrow,
            "am",
            None,
            Some(5_000),
        ),
        p(
            "Onda corta 11 m",
            25885 * K,
            narrow,
            "am",
            None,
            Some(5_000),
        ),
        p("Banda aérea", 119_500 * K, wide, "am", None, Some(25_000)),
        // HF: bandas de radioaficionados
        p("80 m", 3_750 * K, narrow, "lsb", None, None),
        p("60 m", 5_360 * K, narrow, "usb", None, None),
        p("40 m", 7_150 * K, narrow, "lsb", None, None),
        p("30 m", 10_125 * K, narrow, "cw", None, None),
        p("20 m", 14_175 * K, narrow, "usb", None, None),
        p("17 m", 18_118 * K, narrow, "usb", None, None),
        p("15 m", 21_225 * K, narrow, "usb", None, None),
        p("12 m", 24_940 * K, narrow, "usb", None, None),
        p(
            "11 m (Banda Ciudadana)",
            27_185 * K,
            narrow,
            "am",
            Some(27_185 * K),
            Some(5_000),
        ),
        p("10 m", 28_500 * K, narrow, "usb", None, None),
        p(
            "CW 40 m",
            7_150_000,
            narrow,
            "cwdecoder",
            Some(7_030_000),
            None,
        ),
        // HF: modos digitales (frecuencias del plan de banda de la Región 2)
        p("FT8 80 m", 3_750 * K, narrow, "ft8", Some(3_573 * K), None),
        p("FT8 40 m", 7_150 * K, narrow, "ft8", Some(7_074 * K), None),
        p(
            "FT8 30 m",
            10_125_000,
            narrow,
            "ft8",
            Some(10_136_000),
            None,
        ),
        Profile {
            gain: Some(Gain::Auto),
            ..p(
                "FT8 20 m",
                14_175 * K,
                narrow,
                "ft8",
                Some(14_074 * K),
                None,
            )
        },
        p(
            "FT8 15 m",
            21_225 * K,
            narrow,
            "ft8",
            Some(21_074 * K),
            None,
        ),
        p(
            "FT8 10 m",
            28_500 * K,
            narrow,
            "ft8",
            Some(28_074 * K),
            None,
        ),
        p("FT8 6 m", 50_300_000, narrow, "ft8", Some(50_313_000), None),
        p("FT4 40 m", 7_150 * K, narrow, "ft4", Some(7_047_500), None),
        p(
            "FT4 20 m",
            14_175 * K,
            narrow,
            "ft4",
            Some(14_080 * K),
            None,
        ),
        p(
            "WSPR 40 m",
            7_150_000,
            narrow,
            "wspr",
            Some(7_038_600),
            None,
        ),
        p(
            "WSPR 20 m",
            14_175 * K,
            narrow,
            "wspr",
            Some(14_095_600),
            None,
        ),
        p("JS8 40 m", 7_150_000, narrow, "js8", Some(7_078_000), None),
        p(
            "SSTV 20 m",
            14_175_000,
            narrow,
            "sstv",
            Some(14_230_000),
            None,
        ),
        p(
            "NAVTEX (avisos a barcos)",
            700_000,
            narrow,
            "navtex",
            Some(518_000),
            None,
        ),
        p(
            "Fax meteorológico",
            8_600_000,
            narrow,
            "fax",
            Some(8_675_100),
            None,
        ),
        p(
            "DSC onda corta (barcos)",
            8_600_000,
            narrow,
            "dsc",
            Some(8_414_500),
            None,
        ),
        p(
            "HFDL (aviones)",
            8_900_000,
            narrow,
            "hfdl",
            Some(8_957_000),
            None,
        ),
        // VHF / UHF
        p("2 m", 145 * M, wide, "nfm", None, Some(12_500)),
        p(
            "APRS 2 m",
            145 * M,
            wide,
            "packet",
            Some(144_930 * K),
            Some(5_000),
        ),
        p(
            "VHF marina",
            157_000_000,
            wide,
            "nfm",
            Some(156_800_000),
            Some(25_000),
        ),
        // Los dos canales de los Meteor-M: 137,1 y 137,9 MHz.
        p(
            "Satélites Meteor",
            137_500_000,
            narrow,
            "meteor",
            Some(137_900_000),
            Some(100_000),
        ),
        p(
            "DSC VHF (barcos)",
            157_000_000,
            wide,
            "dscvhf",
            Some(156_525_000),
            Some(25_000),
        ),
        p(
            "AIS (barcos)",
            162 * M,
            wide,
            "ais",
            Some(161_975 * K),
            Some(25_000),
        ),
        p("70 cm", 435 * M, wide, "nfm", None, Some(12_500)),
        p("DMR 70 cm", 439_000_000, wide, "dmr", None, Some(12_500)),
        p("Radiosondas (globos)", 403 * M, wide, "sonde", None, None),
        p(
            "LoRa APRS 70 cm",
            434 * M,
            wide,
            "lora",
            Some(433_775 * K),
            None,
        ),
        p(
            "LoRa 33 cm (Meshtastic)",
            920_500 * K,
            wide,
            "lora",
            Some(919_875 * K),
            None,
        ),
        p(
            "Handys FRS / GMRS",
            463_000_000,
            wide,
            "nfm",
            Some(462_562_500),
            Some(12_500),
        ),
        p(
            "Sensores 433 MHz",
            434 * M,
            narrow,
            "ism",
            Some(433_920 * K),
            None,
        ),
        p("Sensores 915 MHz", 915_000_000, narrow, "ism", None, None),
        p(
            "Pagers 930 MHz",
            930_500_000,
            wide,
            "flex",
            Some(929_612_500),
            Some(12_500),
        ),
        // Aviones
        p(
            "ACARS (aviones)",
            131 * M,
            wide,
            "acars",
            Some(131_550 * K),
            Some(25_000),
        ),
        p(
            "VDL2 (aviones)",
            136_500 * K,
            wide,
            "vdl2",
            Some(136_975 * K),
            Some(25_000),
        ),
        p("ADS-B (aviones)", 1_090 * M, wide, "adsb", None, None),
    ]
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("error en la configuración: {0}")]
    Parse(#[from] Box<figment::Error>),
    #[error("configuración inválida: {0}")]
    Invalid(Text),
}

impl ConfigError {
    /// El error en todos los idiomas, para mostrarlo en la interfaz.
    pub fn text(&self) -> Text {
        match self {
            ConfigError::Parse(e) => Text {
                es: format!("error en la configuración: {e}"),
                en: format!("configuration error: {e}"),
            },
            ConfigError::Invalid(t) => Text {
                es: format!("configuración inválida: {}", t.es),
                en: format!("invalid configuration: {}", t.en),
            },
        }
    }
}

impl Config {
    /// Carga `path` si existe, aplica `RSDR_SECCION__CAMPO` y valida.
    pub fn load(path: Option<&Path>) -> Result<Self, ConfigError> {
        let mut fig = Figment::from(Serialized::defaults(Config::default()));
        if let Some(p) = path {
            fig = fig.merge(Toml::file(p));
        }
        fig = fig.merge(Self::env());
        let cfg: Config = fig.extract().map_err(Box::new)?;
        cfg.finish()
    }

    /// Variables `RSDR_SECCION__CAMPO`. Las que no tienen `__` (como `RSDR_CONFIG`
    /// o `RSDR_LOG`) son opciones del binario, no de este archivo.
    fn env() -> Env {
        Env::prefixed("RSDR_")
            .filter(|k| k.as_str().contains("__"))
            .split("__")
    }

    /// Lee un TOML desde texto (sin variables de entorno). Útil en tests y en el asistente.
    pub fn from_toml_str(s: &str) -> Result<Self, ConfigError> {
        let cfg: Config = Figment::from(Serialized::defaults(Config::default()))
            .merge(Toml::string(s))
            .extract()
            .map_err(Box::new)?;
        cfg.finish()
    }

    /// Completa los valores que faltan y valida. Lo usa también la pantalla de configuración.
    pub fn finish(mut self) -> Result<Self, ConfigError> {
        self.apply_defaults();
        self.validate()?;
        Ok(self)
    }

    /// El archivo `config.toml` correspondiente a esta configuración.
    pub fn to_toml(&self) -> String {
        let body =
            toml::to_string_pretty(self).expect("la configuración siempre se puede serializar");
        format!(
            "# Configuración de RustySDR. La pantalla de configuración de la web reescribe este archivo.\n\
             # Ejemplo comentado: config.example.toml\n\n{body}"
        )
    }

    /// Agrega, al final de cada receptor, los perfiles por defecto que no están en `known` (los que
    /// la instalación ya conocía). No cambia los que hay ni repone los borrados. Un receptor que
    /// no usa ninguno de los perfiles por defecto queda como está. Devuelve los nombres agregados.
    pub fn add_new_profiles(&mut self, known: &[String]) -> Vec<String> {
        let mut added = Vec::new();
        for r in &mut self.receivers {
            let has = |name: &str| r.profiles.iter().any(|p| p.name == name);
            let uses = |name: &String| has(name) || has(english_name(name));
            if !known.iter().any(uses) {
                continue;
            }
            let english = known
                .iter()
                .any(|n| english_name(n) != n && has(english_name(n)));
            let mut new = spanish_profiles();
            new.retain(|p| !known.contains(&p.name) && !uses(&p.name));
            for mut p in new {
                if english {
                    p.name = english_name(&p.name).into();
                }
                added.push(p.name.clone());
                r.profiles.push(p);
            }
        }
        added
    }

    /// Sin receptores configurados, arranca uno automático (el primer RTL-SDR, o uno simulado
    /// si no hay hardware). Un receptor sin perfiles recibe los perfiles por defecto.
    fn apply_defaults(&mut self) {
        if self.receivers.is_empty() {
            self.receivers.push(ReceiverConfig {
                id: "rtl".into(),
                name: Some("RTL-SDR".into()),
                enabled: true,
                device: "auto".into(),
                gain: None,
                ppm: 0,
                bias_tee: false,
                antenna: None,
                gains: Default::default(),
                settings: Default::default(),
                background: Background::default(),
                recordings: Vec::new(),
                profiles: Vec::new(),
            });
        }
        for r in &mut self.receivers {
            if r.profiles.is_empty() {
                r.profiles = default_profiles_in(self.server.language.unwrap_or_default());
            }
        }
    }

    fn validate(&self) -> Result<(), ConfigError> {
        let bad = |t: Text| Err(ConfigError::Invalid(t));
        let fft = self.server.fft_size;
        if !(256..=65536).contains(&fft) || !fft.is_power_of_two() {
            return bad(text!(
                "server.fft_size = {fft}: debe ser potencia de dos entre 256 y 65536",
                "server.fft_size = {fft}: must be a power of two between 256 and 65536"
            ));
        }
        if !(1..=60).contains(&self.server.fft_fps) {
            return bad(text!(
                "server.fft_fps debe estar entre 1 y 60",
                "server.fft_fps must be between 1 and 60"
            ));
        }
        if self.server.rewind_mb > 65_536 {
            return bad(text!(
                "server.rewind_mb no puede pasar de 65536",
                "server.rewind_mb cannot be more than 65536"
            ));
        }
        if self.server.iq_khz > 768 {
            return bad(text!(
                "server.iq_khz no puede pasar de 768",
                "server.iq_khz cannot be more than 768"
            ));
        }
        for s in &self.satellites.list {
            let (name, norad) = (&s.name, s.norad);
            if name.trim().is_empty() || !(1..=99_999).contains(&norad) {
                return bad(text!(
                    "el satélite {name:?} necesita un nombre y su número de NORAD (hasta 5 cifras)",
                    "the satellite {name:?} needs a name and its NORAD number (up to 5 digits)"
                ));
            }
        }
        if self.satellites.min_elevation > 80 {
            return bad(text!(
                "la elevación mínima de los satélites tiene que estar entre 0 y 80 grados",
                "the minimum elevation of the satellites must be between 0 and 80 degrees"
            ));
        }
        let a = &self.access;
        for time in [&a.hours_from, &a.hours_to] {
            if minute_of_day(time).is_none() {
                return bad(text!(
                    "access: la hora {time:?} no es válida, tiene que ser como 08:30",
                    "access: the time {time:?} is not valid, it must look like 08:30"
                ));
            }
        }
        if !a.password.is_empty() && a.password.trim().chars().count() < 6 {
            return bad(text!(
                "la contraseña para escuchar tiene que tener al menos 6 caracteres",
                "the password to listen must have at least 6 characters"
            ));
        }
        if a.welcome.chars().count() > 2000 {
            return bad(text!(
                "el mensaje de bienvenida puede tener hasta 2000 caracteres",
                "the welcome message can have up to 2000 characters"
            ));
        }
        if self.server.name.trim().is_empty() {
            return bad(text!(
                "server.name no puede estar vacío",
                "server.name cannot be empty"
            ));
        }
        if let Some(l) = &self.server.location {
            if !(-90.0..=90.0).contains(&l.lat) || !(-180.0..=180.0).contains(&l.lon) {
                return bad(text!(
                    "server.location: la latitud va de -90 a 90 y la longitud de -180 a 180",
                    "server.location: latitude goes from -90 to 90 and longitude from -180 to 180"
                ));
            }
            if l.altitude_m
                .is_some_and(|m| !(-500.0..=9_000.0).contains(&m))
            {
                return bad(text!(
                    "server.location: la altura va de -500 a 9000 metros",
                    "server.location: the altitude goes from -500 to 9000 metres"
                ));
            }
        }
        let geocoder = &self.server.geocoder;
        if !geocoder.is_empty()
            && !geocoder.starts_with("https://")
            && !geocoder.starts_with("http://")
        {
            return bad(text!(
                "server.geocoder: falta https:// en {geocoder:?}",
                "server.geocoder: {geocoder:?} needs https://"
            ));
        }
        let mut ids = std::collections::HashSet::new();
        for r in &self.receivers {
            let id = &r.id;
            if id.is_empty()
                || !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return bad(text!(
                    "id de receptor {id:?}: usá solo letras, números, - y _",
                    "receiver id {id:?}: use only letters, digits, - and _"
                ));
            }
            if let Some(g) = r.gain
                && !(-60.0..=120.0).contains(&g)
            {
                return bad(text!(
                    "receptor {id:?}: la ganancia debe estar entre -60 y 120 dB",
                    "receiver {id:?}: the gain must be between -60 and 120 dB"
                ));
            }
            if !ids.insert(id) {
                return bad(text!(
                    "receptor repetido: {id:?}",
                    "duplicate receiver: {id:?}"
                ));
            }
            if !(2..=720).contains(&r.background.minutes) {
                return bad(text!(
                    "receptor {id:?}: el turno en segundo plano debe durar entre 2 y 720 minutos",
                    "receiver {id:?}: background turns must last between 2 and 720 minutes"
                ));
            }
            for s in &r.background.slots {
                let name = &s.profile;
                if !r.profiles.iter().any(|p| &p.name == name) {
                    return bad(text!(
                        "receptor {id:?}: el segundo plano usa el perfil {name:?}, que no existe",
                        "receiver {id:?}: the background list uses profile {name:?}, which does not exist"
                    ));
                }
                for time in [&s.from, &s.to] {
                    if minute_of_day(time).is_none() {
                        return bad(text!(
                            "receptor {id:?}: la hora {time:?} del segundo plano no es válida (HH:MM)",
                            "receiver {id:?}: the background time {time:?} is not valid (HH:MM)"
                        ));
                    }
                }
            }
            for t in &r.recordings {
                let name = &t.name;
                if name.trim().is_empty() {
                    return bad(text!(
                        "receptor {id:?}: hay una grabación sin nombre",
                        "receiver {id:?}: a recording has no name"
                    ));
                }
                let date = t.date.as_deref().is_none_or(|d| parse_date(d).is_some());
                if !date || [&t.from, &t.to].iter().any(|h| minute_of_day(h).is_none()) {
                    return bad(text!(
                        "la grabación {name:?} tiene una fecha o una hora que no es válida",
                        "the recording {name:?} has a date or time that is not valid"
                    ));
                }
                if !r.profiles.iter().any(|p| p.reaches(t.freq)) {
                    let freq = t.freq;
                    return bad(text!(
                        "la grabación {name:?} es en {freq}, y ningún perfil del receptor llega a esa frecuencia: agregá uno",
                        "the recording {name:?} is on {freq}, and no profile of the receiver reaches that frequency: add one"
                    ));
                }
            }
            for p in &r.profiles {
                let name = &p.name;
                if name.trim().is_empty() {
                    return bad(text!(
                        "receptor {id:?}: hay un perfil sin nombre",
                        "receiver {id:?}: a profile has no name"
                    ));
                }
                if p.center.0 == 0 {
                    return bad(text!(
                        "perfil {name:?} de {id:?}: falta la frecuencia central",
                        "profile {name:?} of {id:?}: the center frequency is missing"
                    ));
                }
                if p.sample_rate.0 == 0 {
                    return bad(text!(
                        "perfil {name:?} de {id:?}: sample_rate no puede ser 0",
                        "profile {name:?} of {id:?}: sample_rate cannot be 0"
                    ));
                }
                if let Some(f) = p.start_freq
                    && f.0.abs_diff(p.center.0) > p.sample_rate.0 / 2
                {
                    let center = p.center;
                    let half = Hz(p.sample_rate.0 / 2);
                    return bad(text!(
                        "perfil {name:?} de {id:?}: la frecuencia inicial {f} queda fuera de la banda ({center} ± {half})",
                        "profile {name:?} of {id:?}: the start frequency {f} is outside the band ({center} ± {half})"
                    ));
                }
                if let Some(Gain::Db(g)) = p.gain
                    && !(-60.0..=120.0).contains(&g)
                {
                    return bad(text!(
                        "perfil {name:?} de {id:?}: la ganancia debe estar entre -60 y 120 dB",
                        "profile {name:?} of {id:?}: the gain must be between -60 and 120 dB"
                    ));
                }
                let (lo, hi) = p.waterfall_levels();
                if lo >= hi || !(-200.0..=20.0).contains(&lo) || !(-200.0..=20.0).contains(&hi) {
                    return bad(text!(
                        "perfil {name:?} de {id:?}: los niveles de la cascada tienen que ir de menor a mayor, entre -200 y 20 dBFS",
                        "profile {name:?} of {id:?}: the waterfall levels must go from low to high, between -200 and 20 dBFS"
                    ));
                }
                if let Some(sq) = p.squelch
                    && !(-150.0..=0.0).contains(&sq)
                {
                    return bad(text!(
                        "perfil {name:?} de {id:?}: el squelch debe estar entre -150 y 0 dBFS",
                        "profile {name:?} of {id:?}: the squelch must be between -150 and 0 dBFS"
                    ));
                }
                if p.tuning_step == Some(0) {
                    return bad(text!(
                        "perfil {name:?} de {id:?}: el paso de sintonía no puede ser 0",
                        "profile {name:?} of {id:?}: the tuning step cannot be 0"
                    ));
                }
            }
        }
        if !(1..=3).contains(&self.decoders.decoding_depth) {
            return bad(text!(
                "decoders.decoding_depth debe ser 1, 2 o 3",
                "decoders.decoding_depth must be 1, 2 or 3"
            ));
        }
        if !(1..=24 * 30).contains(&self.decoders.map_hours) {
            return bad(text!(
                "decoders.map_hours debe estar entre 1 y 720",
                "decoders.map_hours must be between 1 and 720"
            ));
        }
        self.validate_reports()?;
        if !self.receivers.iter().any(|r| r.enabled) {
            return bad(text!(
                "tiene que haber al menos un receptor habilitado",
                "at least one receiver must be enabled"
            ));
        }
        Ok(())
    }

    /// Solo se exige lo que necesita cada servicio prendido.
    fn validate_reports(&self) -> Result<(), ConfigError> {
        let bad = |t: Text| Err(ConfigError::Invalid(t));
        let r = &self.reports;
        if (r.pskreporter || r.wsprnet) && !looks_like_callsign(&r.callsign) {
            return bad(text!(
                "para reportar a PSKReporter o WSPRnet hace falta tu indicativo",
                "reporting to PSKReporter or WSPRnet needs your callsign"
            ));
        }
        if !r.locator.is_empty() && !looks_like_locator(&r.locator) {
            let l = &r.locator;
            return bad(text!(
                "el locator {l:?} no es válido (ejemplo: GF05te)",
                "locator {l:?} is not valid (example: GF05te)"
            ));
        }
        if (r.pskreporter || r.wsprnet) && r.locator.is_empty() && self.server.location.is_none() {
            return bad(text!(
                "para reportar a PSKReporter o WSPRnet hace falta el locator o la ubicación del receptor",
                "reporting to PSKReporter or WSPRnet needs the locator or the receiver location"
            ));
        }
        if r.aprs.enabled {
            let call = if r.aprs.callsign.is_empty() {
                &r.callsign
            } else {
                &r.aprs.callsign
            };
            if !looks_like_callsign(call) || call.contains('/') {
                return bad(text!(
                    "para pasar paquetes a APRS-IS hace falta tu indicativo (ejemplo: N0CALL-10)",
                    "gating packets to APRS-IS needs your callsign (example: N0CALL-10)"
                ));
            }
            // Con un código que no es un número, APRS-IS no acepta paquetes.
            if r.aprs.passcode.parse::<u16>().is_err() {
                return bad(text!(
                    "para pasar paquetes a APRS-IS hace falta el código (un número) de tu indicativo",
                    "gating packets to APRS-IS needs the passcode (a number) for your callsign"
                ));
            }
            if r.aprs.beacon && self.server.location.is_none() {
                return bad(text!(
                    "para publicar la posición en APRS-IS hace falta la ubicación del receptor",
                    "publishing the position on APRS-IS needs the receiver location"
                ));
            }
        }
        for (on, server) in [
            (r.aprs.enabled, &r.aprs.server),
            (r.mqtt.enabled, &r.mqtt.server),
            (self.rig.enabled, &self.rig.server),
        ] {
            if on && !looks_like_server(server) {
                return bad(text!(
                    "la dirección {server:?} no es válida (equipo:puerto)",
                    "address {server:?} is not valid (host:port)"
                ));
            }
        }
        let topic = r.mqtt.topic.trim_matches('/');
        if r.mqtt.enabled && (topic.is_empty() || topic.contains(['#', '+', '\0'])) {
            return bad(text!(
                "el tema de MQTT no puede estar vacío ni llevar # o +",
                "the MQTT topic cannot be empty or contain # or +"
            ));
        }
        Ok(())
    }

    /// Los receptores habilitados, en orden.
    pub fn enabled_receivers(&self) -> impl Iterator<Item = &ReceiverConfig> {
        self.receivers.iter().filter(|r| r.enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_config_gets_demo_receiver() {
        let c = Config::from_toml_str("").unwrap();
        assert_eq!(c.server.port, 8073);
        assert_eq!(c.receivers.len(), 1);
        assert_eq!(c.receivers[0].device, "auto");
        assert_eq!(c.receivers[0].profiles, default_profiles());
    }

    #[test]
    fn record_format_is_chosen_by_name() {
        let read = |s: &str| Config::from_toml_str(s).map(|c| c.server.record_format);
        assert_eq!(read("").unwrap(), RecordFormat::Wav);
        let opus = "[server]\nrecord_format = 'opus'";
        assert_eq!(read(opus).unwrap(), RecordFormat::Opus);
        assert!(read("[server]\nrecord_format = 'ogg'").is_err());
    }

    #[test]
    fn location_with_place_and_altitude() {
        let read = |s: &str| Config::from_toml_str(&format!("[server]\nlocation = {{ {s} }}"));
        // Las configuraciones de antes solo tienen el punto.
        let old = read("lat = -34.6, lon = -58.4").unwrap();
        let at = old.server.location.clone().unwrap();
        assert_eq!((at.place.as_str(), at.altitude_m), ("", None));
        let full = read("lat = 0, lon = 180, place = 'Ciudad', altitude_m = -3.5").unwrap();
        let again = Config::from_toml_str(&toml::to_string(&full).unwrap()).unwrap();
        assert_eq!(again.server, full.server);
        assert!(read("lat = 91, lon = 0").is_err());
        assert!(read("lat = 0, lon = 181").is_err());
        assert!(read("lat = 0, lon = 0, altitude_m = 9001").is_err());
        assert!(Config::from_toml_str("[server]\ngeocoder = ''").is_ok());
        assert!(Config::from_toml_str("[server]\ngeocoder = 'ejemplo.org'").is_err());
    }

    #[test]
    fn reports_need_their_data() {
        let ok = |s: &str| Config::from_toml_str(s).is_ok();
        let place = "[server]\nlocation = { lat = -34.6, lon = -58.4 }\n";
        assert_eq!(
            Config::from_toml_str("").unwrap().reports,
            Default::default()
        );
        assert!(!ok("[reports]\npskreporter = true"));
        assert!(!ok("[reports]\npskreporter = true\ncallsign = 'N0CALL'"));
        assert!(ok(
            "[reports]\npskreporter = true\ncallsign = 'N0CALL'\nlocator = 'GF05te'"
        ));
        assert!(ok(&format!(
            "{place}[reports]\nwsprnet = true\ncallsign = 'N0CALL'"
        )));
        assert!(!ok("[reports]\nlocator = 'ZZ99'"));
        let aprs = "[reports.aprs]\nenabled = true\ncallsign = 'N0CALL-10'\n";
        assert!(!ok(aprs));
        assert!(ok(&format!("{aprs}passcode = '13023'")));
        assert!(!ok(&format!("{aprs}passcode = '13023'\nbeacon = true")));
        assert!(ok("[reports.mqtt]\nenabled = true"));
        assert!(!ok("[reports.mqtt]\nenabled = true\nserver = 'localhost'"));
        assert!(!ok("[reports.mqtt]\nenabled = true\ntopic = 'a/#'"));
    }

    #[test]
    fn visiting_hours() {
        let at = |h: i64, m: i64| 20_000 * DAY_MS + (h * 60 + m) * 60_000 + 30_000;
        let mut a = AccessConfig::default();
        assert!(a.open_at(at(3, 0)) && a.closes_in(at(3, 0)).is_none());
        a.hours = true;
        assert!(!a.open_at(at(9, 59)) && a.open_at(at(10, 0)) && !a.open_at(at(22, 0)));
        assert_eq!(a.closes_in(at(21, 50)), Some(9 * 60_000 + 30_000));
        assert_eq!(a.opens_at(at(23, 0)), 20_001 * DAY_MS + 600 * 60_000);
        assert_eq!(a.opens_at(at(9, 0)), 20_000 * DAY_MS + 600 * 60_000);
        // De noche, pasando la medianoche.
        (a.hours_from, a.hours_to) = ("22:00".into(), "02:00".into());
        assert!(a.open_at(at(23, 0)) && a.open_at(at(1, 59)) && !a.open_at(at(2, 0)));
        assert_eq!(a.closes_in(at(23, 59)), Some(2 * 3_600_000 + 30_000));
        // Iguales: todo el día.
        a.hours_to = "22:00".into();
        assert!(a.open_at(at(5, 0)) && a.closes_in(at(5, 0)).is_none());
    }

    #[test]
    fn access_is_checked_and_survives_the_file() {
        let read = |s: &str| Config::from_toml_str(&format!("[access]\n{s}"));
        let c = read(
            "profile_change = 'alone'\nreset_profile = true\npassword = 'clave1'\nhours = true\n\
             waterfall = 'minimal'\nwelcome = \"\"\"hola\nqué tal\"\"\"",
        )
        .unwrap();
        assert_eq!(c.access.profile_change, ProfileChange::Alone);
        assert_eq!(Config::from_toml_str(&c.to_toml()).unwrap(), c);
        for bad in [
            "hours_to = '25:00'",
            "password = 'corta'",
            "password = '       '",
            "profile_change = 'nadie'",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn background_schedule() {
        let slot = |profile: &str, from: &str, to: &str| BackgroundSlot {
            profile: profile.into(),
            from: from.into(),
            to: to.into(),
            whole_band: true,
        };
        let mut b = Background {
            enabled: true,
            minutes: 10,
            slots: vec![
                slot("día", "10:00", "20:00"),
                slot("noche", "20:00", "10:00"),
            ],
        };
        let at = |b: &Background, h: u32, m: u32| b.at(h * 60 + m).map(|s| s.profile.clone());
        assert_eq!(at(&b, 10, 0).as_deref(), Some("día"));
        assert_eq!(at(&b, 19, 59).as_deref(), Some("día"));
        assert_eq!(at(&b, 20, 0).as_deref(), Some("noche"));
        assert_eq!(at(&b, 3, 0).as_deref(), Some("noche"));
        // A la misma hora se turnan.
        b.slots.push(slot("siempre", "00:00", "00:00"));
        assert_eq!(at(&b, 12, 0).as_deref(), Some("día"));
        assert_eq!(at(&b, 12, 10).as_deref(), Some("siempre"));
        assert_eq!(at(&b, 12, 20).as_deref(), Some("día"));
        b.slots.truncate(1);
        assert_eq!(at(&b, 3, 0), None);
        b.enabled = false;
        assert_eq!(at(&b, 12, 0), None);
    }

    #[test]
    fn background_survives_the_file_and_is_checked() {
        let toml = |name: &str, from: &str| {
            format!(
                "[[receiver]]\nid = \"a\"\n[receiver.background]\nenabled = true\n\
                 [[receiver.background.slot]]\nprofile = \"{name}\"\nfrom = \"{from}\"\nto = \"18:30\"\n"
            )
        };
        let c = Config::from_toml_str(&toml("AIS (barcos)", "06:00")).unwrap();
        assert!(c.receivers[0].background.slots[0].whole_band);
        assert_eq!(Config::from_toml_str(&c.to_toml()).unwrap(), c);
        assert!(Config::from_toml_str(&toml("no está", "06:00")).is_err());
        assert!(Config::from_toml_str(&toml("AIS (barcos)", "24:00")).is_err());
        assert!(Config::from_toml_str(&toml("AIS (barcos)", "6")).is_err());
    }

    #[test]
    fn recordings_know_their_next_time() {
        let toml = |extra: &str| {
            format!(
                "[[receiver]]\nid = \"a\"\n[[receiver.recording]]\nname = \"x\"\nfreq = \"98.5 MHz\"\n{extra}"
            )
        };
        let task = |extra: &str| {
            let c = Config::from_toml_str(&toml(extra)).unwrap();
            assert_eq!(Config::from_toml_str(&c.to_toml()).unwrap(), c);
            c.receivers[0].recordings[0].clone()
        };
        const HOUR: i64 = 3_600_000;
        // Jueves 24 de diciembre de 2026, 00:00.
        let thu = parse_date("2026-12-24").unwrap() * DAY_MS;
        assert_eq!(thu, 1_798_070_400_000);
        let t = task("from = \"20:00\"\nto = \"22:00\"");
        assert_eq!(t.next(thu), Some((thu + 20 * HOUR, thu + 22 * HOUR)));
        assert!(!t.active(thu) && t.active(thu + 21 * HOUR) && !t.active(thu + 22 * HOUR));
        assert_eq!(t.next(thu + 22 * HOUR).unwrap().0, thu + 44 * HOUR);
        // La del sábado a la noche sigue el domingo.
        let t = task("from = \"22:00\"\nto = \"02:00\"\ndays = [\"sat\"]");
        assert_eq!(t.next(thu), Some((thu + 70 * HOUR, thu + 74 * HOUR)));
        assert!(t.active(thu + 73 * HOUR) && !t.active(thu + 26 * HOUR));
        // Una sola vez, y después nunca más.
        let t = task("from = \"10:00\"\nto = \"11:00\"\ndate = \"2026-12-31\"");
        assert_eq!(t.next(thu).unwrap().0, thu + (7 * 24 + 10) * HOUR);
        assert_eq!(t.next(thu + 8 * DAY_MS), None);
        let t = task("");
        assert!(t.always() && t.on_signal && t.active(thu) && t.active(thu - 1));
        for bad in [
            "from = \"25:00\"",
            "date = \"2026-02-29\"",
            "date = \"24/12/2026\"",
        ] {
            assert!(Config::from_toml_str(&toml(bad)).is_err(), "{bad}");
        }
        // Una frecuencia a la que no llega ningún perfil.
        assert!(Config::from_toml_str(&toml("").replace("98.5", "5000")).is_err());
    }

    /// Una instalación nueva, con o sin copiar el ejemplo, arranca igual.
    #[test]
    fn example_config_is_the_default() {
        let example = Config::from_toml_str(include_str!("../../../config.example.toml")).unwrap();
        assert_eq!(example, Config::from_toml_str("").unwrap());
        assert_eq!(example.receivers[0].profiles.len(), 63);
    }

    #[test]
    fn an_update_only_adds_new_profiles() {
        let mut c = Config::from_toml_str("").unwrap();
        let known = old_default_names();
        assert_eq!(known.len(), 26);
        let list = &mut c.receivers[0].profiles;
        // Una instalación anterior, con uno borrado, uno cambiado y uno propio en el medio.
        list.retain(|p| known.contains(&p.name) && p.name != "80 m");
        list[0].center = Hz(99_000_000);
        let mut own = list[1].clone();
        own.name = "Repetidora".into();
        list.insert(3, own);
        let before = list.clone();
        let mut only_own = c.receivers[0].clone();
        only_own.id = "otro".into();
        only_own.profiles.retain(|p| p.name == "Repetidora");
        c.receivers.push(only_own.clone());

        let mut english = c.clone();
        for p in &mut english.receivers[0].profiles {
            p.name = english_name(&p.name).into();
        }

        assert_eq!(c.add_new_profiles(&known).len(), 37);
        let now = &c.receivers[0].profiles;
        assert_eq!(now[..before.len()], before);
        assert!(now.iter().any(|p| p.name == "ADS-B (aviones)"));
        assert!(
            !now.iter().any(|p| p.name == "80 m"),
            "no repone los borrados"
        );
        assert_eq!(c.receivers[1], only_own);

        // La segunda vez ya no hay nada que agregar, aunque borren alguno.
        c.receivers[0].profiles.pop();
        assert!(c.add_new_profiles(&default_names()).is_empty());

        let added = english.add_new_profiles(&known);
        assert!(added.contains(&"ADS-B (aircraft)".to_string()));
        assert_eq!(added.len(), 37);
    }

    #[test]
    fn default_profiles_are_valid() {
        let mut c = Config::default();
        c.receivers.push(ReceiverConfig {
            id: "x".into(),
            name: None,
            enabled: true,
            device: "simulated".into(),
            gain: None,
            ppm: 0,
            bias_tee: false,
            antenna: None,
            gains: Default::default(),
            settings: Default::default(),
            background: Background::default(),
            recordings: Vec::new(),
            profiles: default_profiles(),
        });
        c.finish().expect("los perfiles por defecto validan");
        let en = default_profiles_in(Lang::En);
        assert!(en.iter().any(|p| p.name == "AIS (ships)"));
        assert_eq!(en.len(), default_profiles().len());
    }

    #[test]
    fn profile_gain_auto_or_db() {
        let c = Config::from_toml_str(
            "[[receiver]]\nid = \"a\"\ngain = 20.0\n[[receiver.profile]]\nname = \"x\"\ncenter = \"7.1 MHz\"\ngain = \"auto\"\n[[receiver.profile]]\nname = \"y\"\ncenter = \"14.1 MHz\"\ngain = 33.8\nwaterfall_min = -90\nwaterfall_max = -30\n[[receiver.profile]]\nname = \"z\"\ncenter = \"21.1 MHz\"",
        )
        .unwrap();
        let r = &c.receivers[0];
        assert_eq!(r.profiles[0].effective_gain(r), None);
        assert_eq!(r.profiles[1].effective_gain(r), Some(33.8));
        assert_eq!(r.profiles[2].effective_gain(r), Some(20.0));
        assert_eq!(r.profiles[1].waterfall_levels(), (-90.0, -30.0));
        let again = Config::from_toml_str(&c.to_toml()).unwrap();
        assert_eq!(c, again);
        assert!(Config::from_toml_str("[[receiver]]\nid = \"a\"\n[[receiver.profile]]\nname = \"x\"\ncenter = 1\ngain = \"max\"").is_err());
    }

    #[test]
    fn rejects_bad_fft_size() {
        let e = Config::from_toml_str("[server]\nfft_size = 1000").unwrap_err();
        assert!(e.to_string().contains("fft_size"));
    }

    #[test]
    #[allow(clippy::result_large_err)] // la firma la impone figment::Jail
    fn env_overrides_and_ignores_binary_options() {
        figment::Jail::expect_with(|jail| {
            jail.set_env("RSDR_SERVER__PORT", "9000");
            jail.set_env("RSDR_CONFIG", "/data/config.toml");
            jail.set_env("RSDR_LOG_JSON", "true");
            let c = Config::load(None).expect("carga");
            assert_eq!(c.server.port, 9000);
            Ok(())
        });
    }

    #[test]
    fn toml_roundtrip() {
        let c = Config::from_toml_str(include_str!("../../../config.example.toml")).unwrap();
        let again = Config::from_toml_str(&c.to_toml()).unwrap();
        assert_eq!(c, again);
    }

    #[test]
    fn rejects_bad_receiver_id() {
        let e = Config::from_toml_str("[[receiver]]\nid = \"a|b\"").unwrap_err();
        assert!(e.to_string().contains("id de receptor"));
    }

    #[test]
    fn rejects_unknown_fields() {
        assert!(Config::from_toml_str("[server]\nprot = 80").is_err());
    }
}
