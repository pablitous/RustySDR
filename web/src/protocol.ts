// Tipos del protocolo v2. Espejo de crates/rsdr-core/src/protocol.rs.
import type { RecordFormat } from './encoders';

export const PROTOCOL_VERSION = 2;

export type AnalogMode = 'am' | 'sam' | 'nfm' | 'wfm' | 'usb' | 'lsb' | 'cw';
/** Modos que dan mensajes con estación: van a la lista y al mapa. */
/** Mapas de fondo: están en `map/styles.ts`. */
export type MapStyle =
  | 'osm'
  | 'opentopo'
  | 'esri-topo'
  | 'esri-street'
  | 'esri-imagery'
  | 'esri-natgeo'
  | 'esri-gray'
  | 'carto-positron'
  | 'carto-dark'
  | 'carto-voyager'
  | 'stadia-alidade'
  | 'stadia-dark';

export type SpotMode =
  | 'ft8'
  | 'ft4'
  | 'wspr'
  | 'jt65'
  | 'jt9'
  | 'q65'
  | 'fst4'
  | 'fst4w'
  | 'msk144'
  | 'js8'
  | 'packet'
  | 'ais'
  | 'adsb'
  | 'uat'
  | 'vdl2'
  | 'hfdl'
  | 'sonde'
  | 'lora'
  | 'dsc'
  | 'dscvhf';
/** Modos que dan texto corrido. */
export type TextModeName = 'cwdecoder' | 'rtty170' | 'rtty450' | 'rtty85' | 'bpsk31' | 'bpsk63' | 'navtex';
/** Modos que dan imágenes. */
export type ImageModeName = 'sstv' | 'sstvlsb' | 'sstvfm' | 'fax' | 'meteor';
/** Radio digital: da llamadas (quién habla y a quién). */
export type CallModeName = 'dmr' | 'ysf' | 'dstar' | 'nxdn' | 'nxdn96' | 'p25' | 'tetra' | 'm17';
/** Modos que dan mensajes sin estación. */
export type PagerModeName = 'pocsag' | 'flex';
/** Mensajes de aparatos sin posición: aviones por ACARS, y sensores. */
export type DeviceModeName = 'acars' | 'ism';
/** Modos que dan avisos sueltos, ya redactados por el servidor. */
export type ReportModeName = 'dsc' | 'dscvhf' | 'selcal' | 'selcalusb' | 'tones' | 'eas';
/** Modos que leen a la vez todas las estaciones de alrededor. */
export type SkimmerModeName = 'cwskimmer' | 'rttyskimmer';
export type DigitalMode =
  | SpotMode
  | ReportModeName
  | SkimmerModeName
  | TextModeName
  | ImageModeName
  | CallModeName
  | PagerModeName
  | DeviceModeName;

/** Una llamada de radio digital. */
export interface CallInfo {
  id: number;
  mode: CallModeName;
  kind: 'voice' | 'data';
  freq: number;
  /** Canal de tiempo (1 o 2; en TETRA, 1 a 4), si se sabe. */
  slot: number | null;
  /** Código de color; en NXDN es el RAN; en M17, el CAN, y en P25, el NAC. */
  color: number | null;
  /** ms desde 1970; sin final mientras sigue. */
  start: number;
  end: number | null;
  /** Faltan si la llamada se agarró empezada. */
  from: string | null;
  to: string | null;
  /** El destino es un grupo. */
  group: boolean | null;
  /** Nombre que manda la radio de quien habla. */
  alias: string | null;
  /** Repetidor por el que pasa; en P25 y TETRA, la red. */
  via: string | null;
  /** Canal que la red le asignó (NXDN, P25 y TETRA), y su frecuencia si se sabe. */
  channel: number | null;
  channel_freq: number | null;
  /** Mensaje corto (D-Star, M17 y TETRA). */
  message: string | null;
  /** Aviso que se manda como un número (TETRA): cada red les da su significado. */
  status: number | null;
  encrypted: boolean;
  emergency: boolean;
}

/** La celda de una red TETRA. */
export interface CellInfo {
  /** País y red. */
  mcc: number;
  mnc: number;
  /** Zona, y frecuencia del canal de control. */
  area: number | null;
  freq: number | null;
  /** Frecuencias de las celdas vecinas. */
  neighbors: number[];
}

/** Lo que dice de sí misma una FM comercial (RDS). */
export interface RdsInfo {
  /** Código de la radio, en hexadecimal. */
  pi: string;
  name: string | null;
  text: string | null;
  /** Tipo de programa (0 a 31; 0 = no informa). */
  program: number;
  /** La radio da información del tránsito, y la está dando ahora. */
  traffic: boolean;
  announcement: boolean;
}

/** Una imagen guardada en el servidor. */
export interface ImageInfo {
  file: string;
  /** Cuándo terminó de llegar (ms desde 1970, UTC). */
  time: number;
  freq: number;
  format: string;
}
export type ModeName = AnalogMode | DigitalMode;

export type ClientMessage =
  | { type: 'hello'; protocol: number; client: string; codecs?: string[]; lang?: string }
  | { type: 'set_lang'; lang: string }
  | { type: 'select_profile'; receiver: string; profile: number }
  | { type: 'tune'; offset_hz: number; mode: ModeName; low_cut?: number; high_cut?: number }
  | { type: 'set_squelch'; db: number | null; auto: boolean }
  | { type: 'set_noise_reduction'; db: number | null; auto: boolean }
  | { type: 'audio'; enabled: boolean }
  | { type: 'voice_slot'; slot: number | null }
  | { type: 'waterfall'; width: number | null; lo?: number; span?: number }
  | { type: 'rewind'; seconds: number | null }
  /** Bajar IQ crudo alrededor de esa frecuencia; `rate` nulo = parar. */
  | { type: 'iq'; freq: number; rate: number | null }
  | { type: 'active' }
  | { type: 'ping'; t: number }
  | { type: 'chat'; name: string; text: string };

/** Para volver atrás en el tiempo, en segundos. */
export interface Rewind {
  available: number;
  /** Cuánto hace que pasó lo que se está oyendo; `null` = en vivo. */
  delay: number | null;
}

/** Una frecuencia que escuchan otros, y cuántos son. */
export interface Tuned {
  freq: number;
  mode: ModeName;
  count: number;
}

export interface ChatLine {
  /** ms desde 1970. */
  time: number;
  name: string;
  text: string;
  /** Lo escribió un usuario con sesión iniciada. */
  verified: boolean;
  /** Es un aviso de la administración. */
  notice: boolean;
}

export interface ProfileInfo {
  name: string;
  center_hz: number;
  sample_rate: number;
  mode: string;
  tuning_step?: number;
}

export interface ReceiverInfo {
  id: string;
  name: string;
  profiles: ProfileInfo[];
}

export interface ModeInfo {
  name: ModeName;
  low_cut: number;
  high_cut: number;
  /** Los digitales se decodifican sobre un modo analógico (`underlying`). */
  kind: 'analog' | 'digital';
  underlying?: AnalogMode;
}

/** Respuesta de `/api/v2/stats`, para el panel de estado. */
export interface ServerStats {
  clients: number;
  cpu_percent: number | null;
  cpu_temp_c: number | null;
}

/** Respuesta de `/api/v2/bandplan`: bandas y bookmarks de la región del receptor. */
export interface Bandplan {
  region: number;
  bands: { name: string; low_hz: number; high_hz: number; tag: string }[];
  marks: BandplanMark[];
}

export interface BandplanMark {
  name: string;
  freq_hz: number;
  /** Modo original; puede ser uno que RustySDR no decodifica. */
  signal: string;
  /** Modo con el que se sintoniza. */
  mode: ModeName;
  description?: string;
  /** Frecuencia de trabajo de un modo digital en el plan de bandas. */
  dial: boolean;
}

/** Un bookmark de un usuario. */
export interface Bookmark {
  /** 0 = nuevo. */
  id: number;
  name: string;
  freq_hz: number;
  mode: ModeName;
  description?: string;
  /** Lo ven todos, también sin iniciar sesión. */
  public: boolean;
  mine: boolean;
}

/** Respuesta de `/api/v2/bookmarks`: los propios y los públicos de los demás, por frecuencia. */
export interface BookmarksResponse {
  /** Quién inició sesión; `null` = nadie. */
  user: string | null;
  marks: Bookmark[];
}

/** Lo que mandó una radiosonda, y lo que se dedujo de sus tramas. */
export interface SondeInfo {
  /** Modelo: `RS41-SGP`, `DFM17`… */
  kind: string;
  serial: string;
  frame?: number;
  altitude_m: number;
  /** Lo más alto que llegó, desde que se la oye. */
  max_altitude_m: number;
  speed_kmh?: number;
  course?: number;
  /** Metros por segundo; negativo si baja. */
  climb_ms?: number;
  temperature_c?: number;
  humidity?: number;
  pressure_hpa?: number;
  battery_v?: number;
  satellites?: number;
  /** Tramas recibidas. */
  messages: number;
}

/** Lo que se entiende de una trama de LoRa. */
export interface LoraInfo {
  net: 'aprs' | 'meshtastic' | 'meshcore' | 'meshcom' | 'lorawan' | 'fanet';
  /** `text`, `position`, `node`, `telemetry`, `weather`, `encrypted`… */
  kind: string;
  /** Quién transmite, y su nombre si se conoce. */
  id?: string;
  name?: string;
  short?: string;
  /** A quién; nada si es para todos. */
  to?: string;
  to_name?: string;
  /** Canal, o de quién es la red. */
  channel?: string;
  text?: string;
  /** Qué es: `repeater`, `paraglider`… */
  role?: string;
  /** Cuántas veces se repitió, y por dónde pasó. */
  hops?: number;
  via?: string;
  altitude_m?: number;
  speed_kmh?: number;
  course?: number;
  climb_ms?: number;
  satellites?: number;
  temperature_c?: number;
  humidity?: number;
  pressure_hpa?: number;
  wind_dir?: number;
  wind_kmh?: number;
  gust_kmh?: number;
  /** Por ciento. */
  battery?: number;
  voltage?: number;
  counter?: number;
  port?: number;
  size?: number;
  /** Cómo llegó: velocidad, ancho y corrimiento de la frecuencia (Hz). */
  sf: number;
  bw: number;
  offset_hz: number;
}

/** Un mensaje decodificado (FT8, FT4, WSPR). */
export interface Decoded {
  mode: SpotMode | PagerModeName | DeviceModeName | ReportModeName | SkimmerModeName;
  /** Inicio del ciclo, ms desde 1970 (UTC). */
  time: number;
  db?: number;
  dt?: number;
  /** Frecuencia absoluta en Hz. */
  freq: number;
  /** El mensaje (en APRS, el paquete en formato TNC2). */
  msg: string;
  callsign?: string;
  locator?: string;
  callee?: string;
  lat?: number;
  lon?: number;
  /** Símbolo APRS: tabla y código. */
  symbol?: string;
  aprs?: AprsInfo;
  ais?: AisInfo;
  adsb?: AircraftInfo;
  sonde?: SondeInfo;
  lora?: LoraInfo;
  /** Mensaje de un avión o para un avión (`callsign` es la matrícula). */
  acars?: {
    flight?: string | null;
    /** Tipo de mensaje: dos caracteres, o un nombre propio en VDL2 y HFDL (`XID`, `POS`, `SPDU`…). */
    label: string;
    /** Del avión a tierra. */
    downlink: boolean;
    /** El mensaje sigue en otro bloque. */
    more?: boolean;
  };
  /** Lo que mandó un sensor, con los nombres de rtl_433. */
  ism?: Record<string, unknown>;
  /** Mensaje de pager; `callee` es la dirección. */
  pager?: {
    kind: 'tone' | 'numeric' | 'text' | 'binary';
    /** Solo en POCSAG. */
    function?: number;
    /** Bits por segundo. */
    baud: number;
    /** A quiénes va un mensaje de grupo (FLEX). */
    group?: string[];
  };
  /** Un aviso ya redactado: título, y nombre y valor de cada dato, en cada idioma. */
  report?: { title: Localized; fields: [Localized, Localized][]; alert: boolean };
}

export type Localized = Record<'es' | 'en', string>;

/** Qué emite: barco clase A o B, estación base, ayuda a la navegación, emergencia, aeronave SAR. */
export type AisKind = 'vessel' | 'class_b' | 'base' | 'aton' | 'sart' | 'sar_aircraft' | 'unknown';

export interface AisInfo {
  channel: 'A' | 'B';
  msg_type: number;
  mmsi: number;
  kind: AisKind;
  name: string | null;
  callsign: string | null;
  /** Tipo de barco (código AIS 20-99). */
  ship_type: number | null;
  /** Estado de navegación (código AIS 0-14). */
  status: number | null;
  speed_kn: number | null;
  course: number | null;
  heading: number | null;
  destination: string | null;
}

/** Lo último que se sabe de un avión (ADS-B). */
export interface AircraftInfo {
  /** Dirección de 24 bits, en hexadecimal. */
  icao: string;
  flight: string | null;
  /** `A1` liviano a `A5` pesado, `A7` helicóptero… */
  category: string | null;
  altitude_ft: number | null;
  on_ground: boolean;
  speed_kn: number | null;
  course: number | null;
  climb_fpm: number | null;
  squawk: string | null;
  messages: number;
}

export interface AprsInfo {
  source: string;
  kind: 'position' | 'object' | 'item' | 'status' | 'message' | 'bulletin' | 'weather' | 'telemetry' | 'other';
  comment: string;
  speed_kmh: number | null;
  course: number | null;
  altitude_m: number | null;
  path: string[];
  weather: {
    temp_c: number | null;
    humidity: number | null;
    wind_kmh: number | null;
    wind_dir: number | null;
    gust_kmh: number | null;
    pressure_hpa: number | null;
    rain_1h_mm: number | null;
  } | null;
}

/** Dónde está el receptor. */
export interface Location {
  lat: number;
  lon: number;
  /** Ciudad, provincia y país. */
  place?: string;
  /** Metros sobre el nivel del mar. */
  altitude_m?: number | null;
}

/** De quién es el receptor y dónde está. */
export interface Station {
  callsign: string;
  nickname: string;
  location: Location | null;
}

/** Estación con locator, para el mapa. */
export interface Spot {
  callsign: string;
  locator: string;
  lat: number;
  lon: number;
  mode: SpotMode;
  band: string | null;
  freq: number;
  db?: number;
  msg: string;
  symbol?: string;
  comment?: string;
  /** Datos del avión (`callsign` es su dirección ICAO). */
  adsb?: AircraftInfo;
  /** Datos de la radiosonda (`callsign` es su número de serie). */
  sonde?: SondeInfo;
  lora?: LoraInfo;
  /** Nombre del barco (AIS: `callsign` es el MMSI), o vuelo del avión. */
  name?: string;
  course?: number;
  speed_kmh?: number;
  /** Barcos: datos para describirlo en el idioma de la interfaz. */
  ais?: { kind?: AisKind; ship_type?: number | null; status?: number | null; heading?: number | null; destination?: string | null };
  time: number;
  receiver: string;
}

export interface ReceiverState {
  receiver: string;
  profile: number;
  center_hz: number;
  sample_rate: number;
  fft_size: number;
  fft_fps: number;
  db_min: number;
  db_max: number;
  waterfall_auto: boolean;
  device: string;
  notice: string | null;
}

export interface DemodState {
  mode: ModeName;
  offset_hz: number;
  low_cut: number;
  high_cut: number;
  squelch_db: number | null;
  /** El servidor lo ajusta según el ruido. */
  squelch_auto: boolean;
}

/** Quién puede cambiar de perfil: cualquiera, un visitante si está solo, o quien inició sesión. */
export type ProfileChange = 'everyone' | 'alone' | 'users';

export type ServerMessage =
  | {
      type: 'welcome';
      protocol: number;
      server: string;
      version: string;
      name: string;
      receivers: ReceiverInfo[];
      modes: ModeInfo[];
      /** Últimos mensajes del chat; `null` si está apagado. */
      chat: ChatLine[] | null;
      record_format: RecordFormat;
      station: Station;
      profile_change: ProfileChange;
      /** La cascada llega reducida, por la configuración del servidor. */
      light_waterfall: boolean;
      /** Mensaje de bienvenida. */
      greeting: string | null;
      /** Ancho máximo del IQ crudo que puede bajar (kHz); 0 = no puede. */
      iq_khz: number;
    }
  | { type: 'iq_start'; freq: number; rate: number; time: number }
  | { type: 'iq_end'; message: string }
  | ({ type: 'chat' } & ChatLine)
  /** Qué escuchan los demás en el mismo receptor: la lista entera. */
  | { type: 'tuned'; others: Tuned[] }
  | { type: 'locked' }
  | { type: 'closing'; seconds: number }
  /** `opens`: fuera de horario, cuándo vuelve a abrir (ms). */
  | { type: 'goodbye'; message: string; opens: number | null }
  | ({ type: 'receiver_state' } & ReceiverState)
  | ({ type: 'demod_state' } & DemodState)
  | { type: 'audio_format'; codec: 'adpcm' | 'pcm16' | 'opus'; sample_rate: number }
  | { type: 'smeter'; db: number }
  | { type: 'idle'; seconds: number }
  | { type: 'squelch'; db: number }
  | ({ type: 'rewind' } & Rewind)
  | { type: 'noise_reduction'; db: number }
  | { type: 'pong'; t: number }
  | { type: 'error'; message: string }
  | ({ type: 'decoded' } & Decoded)
  | { type: 'decoded_text'; mode: DigitalMode; text: string }
  | ({ type: 'call' } & CallInfo)
  | { type: 'rds'; station: RdsInfo | null }
  | { type: 'signal'; mode: CallModeName; on: boolean; color: number | null; cell: CellInfo | null }
  | { type: 'image_start'; mode: DigitalMode; id: number; format: string; width: number; height: number }
  | { type: 'image_end'; mode: DigitalMode; id: number; image: ImageInfo | null }
  | { type: 'decoder_status'; mode: DigitalMode | null; problem: string | null; voice: boolean };

export const FRAME_HEADER_LEN = 8;
export const FrameKind = {
  Waterfall: 0x01,
  Audio: 0x02,
  SecondaryWaterfall: 0x03,
  Image: 0x04,
  Iq: 0x05,
} as const;
/** Fila de cascada completa, o reducida para ahorrar datos. */
export const WaterfallFlags = { Full: 0, Reduced: 1 } as const;
export const AudioFlags = { Pcm16: 0, Adpcm: 1, Opus: 2 } as const;
