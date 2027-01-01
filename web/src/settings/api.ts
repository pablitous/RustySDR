// API de la pantalla de configuración (`/api/v2/auth/*` y `/api/v2/admin/*`).
// La sesión va en una cookie HttpOnly que pone el servidor.

import type { RecordFormat } from '../encoders';
import type { Location, MapStyle, ModeName, ProfileChange } from '../protocol';
import { currentLang, type Lang } from '../i18n';

export interface ServerCfg {
  bind: string;
  port: number;
  name: string;
  callsign?: string;
  nickname?: string;
  location: Location | null;
  /** Servicio para buscar direcciones; vacío = ninguno. */
  geocoder: string;
  fft_size: number;
  fft_fps: number;
  legacy_protocol: boolean;
  /** Idioma predeterminado de la interfaz; null o ausente = el del navegador. */
  language?: Lang | null;
  /** Formato de las grabaciones. */
  record_format: RecordFormat;
  audio_codec: 'adpcm' | 'opus';
  audio_quality: 'low' | 'normal' | 'high';
  /** Memoria para volver atrás, en MB por receptor; 0 = apagado. */
  rewind_mb: number;
  iq_khz: number;
  iq_public: boolean;
}

export interface ProfileCfg {
  name: string;
  /** Frecuencias: texto como "145 MHz" o número en Hz (el servidor acepta las dos formas). */
  center: string | number;
  sample_rate: string | number;
  mode: string;
  start_freq: string | number | null;
  tuning_step: number | null;
  /** 'auto' = AGC, número = dB, null = la del receptor. */
  gain: 'auto' | number | null;
  waterfall_min: number | null;
  waterfall_max: number | null;
  waterfall_auto: boolean;
  /** Squelch inicial en dBFS; null = abierto. */
  squelch: number | null;
}

export interface ReceiverCfg {
  id: string;
  name: string | null;
  enabled: boolean;
  device: string;
  /** dB; null = automática (AGC del sintonizador). */
  gain: number | null;
  ppm: number;
  bias_tee: boolean;
  /** Lo que sigue es solo para los equipos de SoapySDR. */
  antenna?: string | null;
  gains?: Record<string, number>;
  settings?: Record<string, string>;
  background: BackgroundCfg;
  recording: RecordingCfg[];
  profile: ProfileCfg[];
}

export interface SoapyFound {
  label: string;
  /** Lo que va después de `soapy:`. */
  args: string;
}

/** Lo que ofrece un equipo de SoapySDR. */
export interface SoapyAbilities {
  hardware: string;
  antennas: string[];
  gain: [number, number];
  stages: { name: string; min: number; max: number }[];
  agc: boolean;
  /** Anchos de banda: de tanto a tanto (iguales = ese solo). */
  rates: [number, number][];
}

export const WEEK = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'] as const;

/** Algo para grabar en el servidor. */
export interface RecordingCfg {
  name: string;
  enabled: boolean;
  freq: string | number;
  mode: string;
  /** Horas UTC, «HH:MM»; iguales = todo el día. */
  from: string;
  to: string;
  /** Vacío = todos. */
  days: (typeof WEEK)[number][];
  /** Una sola vez, «AAAA-MM-DD». */
  date?: string;
  on_signal: boolean;
  force: boolean;
}

export interface SatellitesCfg {
  enabled: boolean;
  receive: boolean;
  force: boolean;
  /** Grados. */
  min_elevation: number;
  satellite: {
    name: string;
    norad: number;
    receive: boolean;
    downlinks: { freq: string | number; mode: ModeName }[];
  }[];
}

export interface RecordingsCfg {
  format: 'opus' | 'wav';
  /** 0 = sin límite. */
  max_mb: number;
  public: boolean;
}

/** Qué decodificar cuando no hay nadie conectado. */
export interface BackgroundCfg {
  enabled: boolean;
  /** Minutos de cada turno, si hay varios a la misma hora. */
  minutes: number;
  slot: {
    profile: string;
    /** Horas UTC, «HH:MM»; iguales = todo el día. */
    from: string;
    to: string;
    whole_band: boolean;
  }[];
}

export interface DecodersCfg {
  /** Carpeta de WSJT-X (vacío = buscarla sola). */
  wsjt_path: string | null;
  /** Carpeta de rtl_433 (vacío = buscarlo solo). */
  rtl_433_path: string | null;
  /** Dirección de codecserver (vacío = sin voz digital). */
  codecserver: string | null;
  decoding_depth: number;
  map_hours: number;
  map_style: MapStyle;
  /** Faltan si están vacías. */
  carto_key?: string;
  stadia_key?: string;
}

/** Límites para los visitantes; en los números, 0 = sin límite. */
export interface AccessCfg {
  max_clients: number;
  /** Minutos sin tocar nada. */
  idle_minutes: number;
  max_per_ip: number;
  session_minutes: number;
  chat: boolean;
  show_tuning: boolean;
  trust_proxy: boolean;
  profile_change: ProfileChange;
  reset_profile: boolean;
  /** Contraseña para escuchar; vacía = abierto a cualquiera. */
  password: string;
  hours: boolean;
  /** UTC, `HH:MM`. */
  hours_from: string;
  hours_to: string;
  waterfall: 'full' | 'reduced' | 'minimal';
  welcome: string;
}

export interface AprsCfg {
  enabled: boolean;
  callsign: string;
  passcode: string;
  server: string;
  beacon: boolean;
}

export interface MqttCfg {
  enabled: boolean;
  server: string;
  user: string;
  password: string;
  topic: string;
}

export interface ReportsCfg {
  callsign: string;
  /** Vacío = el de la ubicación del receptor. */
  locator: string;
  antenna: string;
  pskreporter: boolean;
  wsprnet: boolean;
  aprs: AprsCfg;
  mqtt: MqttCfg;
}

/** Cómo le va a un servicio de reportes desde que arrancó. */
export interface ReportStatus {
  sent: number;
  /** Último envío, ms desde 1970. */
  last: number | null;
  error: Record<Lang, string> | null;
}

export interface Config {
  server: ServerCfg;
  receiver: ReceiverCfg[];
  decoders: DecodersCfg;
  access: AccessCfg;
  reports: ReportsCfg;
  rig: { enabled: boolean; server: string };
  recordings: RecordingsCfg;
  satellites: SatellitesCfg;
  /** `keep_days`: 0 = todos. */
  statistics: { enabled: boolean; public: boolean; keep_days: number };
  /** Qué se puede consultar desde otros programas. */
  api: { enabled: boolean; ships: boolean };
}

/** En los límites, 0 = sin límite. */
export interface ApiKeySettings {
  name: string;
  per_minute: number;
  per_day: number;
}

export interface ApiKeyInfo extends ApiKeySettings {
  id: string;
  created: number;
  /** Consultas de hoy (UTC), y la última (ms). */
  today: number;
  last: number | null;
}

export interface Visitors {
  clients: {
    id: number;
    ip: string;
    since: number;
    user: string | null;
    name: string | null;
    receiver: string;
    freq: number;
    mode: string;
    audio: boolean;
  }[];
  bans: { net: string; note: string; since: number; until: number | null }[];
}

/** La lista propia se suma a la base, o la reemplaza. */
export type SelcalUse = 'add' | 'replace';

export interface SelcalStatus {
  base: { aircraft: number; fetched: number } | null;
  own: { aircraft: number; mode: SelcalUse } | null;
  /** Líneas del archivo recién cargado que no se entendieron. */
  skipped: number[];
}

export interface ConfigResponse {
  config: Config;
  path: string;
  env_overrides: string[];
  /** Programas aparte que encontró el servidor (null = no están). */
  wsjt: { jt9: string | null; wsprd: string | null; rtl_433: string | null };
  modes: string[];
  default_profiles: ProfileCfg[];
}

export interface Me {
  user: string | null;
  setup_required: boolean;
  setup_allowed: boolean;
}

export interface UserInfo {
  user: string;
  enabled: boolean;
}

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
  ) {
    super(message);
  }
}

export async function call<T>(method: string, url: string, body?: unknown): Promise<T> {
  const res = await fetch(url, {
    method,
    credentials: 'same-origin',
    // Los errores del servidor vienen en el idioma elegido.
    headers: {
      'Accept-Language': currentLang(),
      ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  let data: unknown = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    /* respuesta sin JSON */
  }
  if (!res.ok) {
    const msg = (data as { error?: string } | null)?.error ?? `Error ${res.status}`;
    throw new ApiError(res.status, msg);
  }
  return data as T;
}

export const api = {
  me: () => call<Me>('GET', '/api/v2/auth/me'),
  login: (user: string, password: string) => call<{ user: string }>('POST', '/api/v2/auth/login', { user, password }),
  setup: (user: string, password: string) => call<{ user: string }>('POST', '/api/v2/auth/setup', { user, password }),
  listen: (password: string) => call<unknown>('POST', '/api/v2/auth/listen', { password }),
  logout: () => call<unknown>('POST', '/api/v2/auth/logout'),
  getConfig: () => call<ConfigResponse>('GET', '/api/v2/admin/config'),
  putConfig: (c: Config) => call<{ saved: boolean; restart_required: boolean }>('PUT', '/api/v2/admin/config', c),
  devices: () => call<{ rtlsdr: number }>('GET', '/api/v2/admin/devices'),
  soapyFind: () => call<SoapyFound[]>('GET', '/api/v2/admin/devices/soapy'),
  soapyAbilities: (args: string) =>
    call<SoapyAbilities>('GET', `/api/v2/admin/devices/soapy?args=${encodeURIComponent(args)}`),
  reports: () => call<Record<string, ReportStatus>>('GET', '/api/v2/admin/reports'),
  users: () => call<UserInfo[]>('GET', '/api/v2/admin/users'),
  addUser: (user: string, password: string) => call<UserInfo[]>('POST', '/api/v2/admin/users', { user, password }),
  removeUser: (user: string) => call<UserInfo[]>('DELETE', `/api/v2/admin/users/${encodeURIComponent(user)}`),
  visitors: () => call<Visitors>('GET', '/api/v2/admin/clients'),
  kick: (id: number) => call<Visitors>('DELETE', `/api/v2/admin/clients/${id}`),
  ban: (net: string, note: string, hours: number | null) =>
    call<Visitors>('POST', '/api/v2/admin/bans', { net, note, hours }),
  unban: (net: string) => call<Visitors>('DELETE', '/api/v2/admin/bans', { net }),
  apiKeys: () => call<{ keys: ApiKeyInfo[] }>('GET', '/api/v2/admin/api-keys'),
  createApiKey: (s: ApiKeySettings) => call<{ key: string; keys: ApiKeyInfo[] }>('POST', '/api/v2/admin/api-keys', s),
  changeApiKey: (id: string, s: ApiKeySettings) =>
    call<{ keys: ApiKeyInfo[] }>('PUT', `/api/v2/admin/api-keys/${id}`, s),
  removeApiKey: (id: string) => call<{ keys: ApiKeyInfo[] }>('DELETE', `/api/v2/admin/api-keys/${id}`),
  announce: (text: string) => call<unknown>('POST', '/api/v2/admin/chat', { text }),
  clearChat: () => call<unknown>('DELETE', '/api/v2/admin/chat'),
  restore: (backup: unknown) =>
    call<{ restored: boolean; restart_required: boolean }>('POST', '/api/v2/admin/restore', backup),
  selcal: () => call<SelcalStatus>('GET', '/api/v2/admin/selcal'),
  /** Sin `csv`, solo cambia cómo se usa la lista que ya está. */
  selcalLoad: (mode: SelcalUse, csv?: string) => call<SelcalStatus>('POST', '/api/v2/admin/selcal', { mode, csv }),
  selcalRemove: () => call<SelcalStatus>('DELETE', '/api/v2/admin/selcal'),
  selcalDownload: () => call<SelcalStatus>('POST', '/api/v2/admin/selcal/download'),
  changePassword: (current: string, next: string) =>
    call<unknown>('POST', '/api/v2/admin/password', { current, new: next }),
};

/** Interpreta "98.0 MHz", "2400 kHz", "7.1M" o un número en Hz, como el servidor. */
export function parseHz(v: string | number | null | undefined): number | null {
  if (v === null || v === undefined) return null;
  if (typeof v === 'number') return Number.isFinite(v) && v >= 0 ? Math.round(v) : null;
  const t = v.trim().replace(',', '.');
  const m = /^([0-9_.]+)\s*([a-zA-Z]*)$/.exec(t);
  if (!m) return null;
  const num = Number(m[1].replace(/_/g, ''));
  const mult: Record<string, number> = { '': 1, hz: 1, k: 1e3, khz: 1e3, m: 1e6, mhz: 1e6, g: 1e9, ghz: 1e9 };
  const k = mult[m[2].toLowerCase()];
  if (!Number.isFinite(num) || k === undefined) return null;
  return Math.round(num * k);
}

/** Texto legible de una frecuencia en Hz, como lo escribe el servidor. */
export function formatHz(hz: number): string {
  const trim = (x: number) => String(Number(x.toFixed(6)));
  if (hz >= 1e9) return `${trim(hz / 1e9)} GHz`;
  if (hz >= 1e6) return `${trim(hz / 1e6)} MHz`;
  if (hz >= 1e3) return `${trim(hz / 1e3)} kHz`;
  return `${hz} Hz`;
}
