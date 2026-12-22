// Emisoras de onda corta al aire en este momento, según los horarios de EiBi (los baja el servidor).
import { useEffect } from 'react';
import { create } from 'zustand';
import { useLang, useT, type Dict, type Lang } from './i18n';
import type { ModeName } from './protocol';
import { ApiError, call } from './settings/api';

export interface Site {
  /** Código ISO 3166 del país, o su nombre si no tiene. */
  country: string;
  name: string | null;
  lat: number | null;
  lon: number | null;
}

export interface Station {
  freq_hz: number;
  mode: ModeName;
  station: string;
  /** Horario UTC, «HHMM». */
  from: string;
  to: string;
  /** Código ISO 639-3 (si tiene) y nombre en inglés. */
  languages: [string | null, string][];
  /** Zona a la que apunta (`SAm`, `Eu`…), o el país (código ISO, o nombre si no tiene). */
  area: string | null;
  towards: string | null;
  site: Site;
  irregular: boolean;
}

interface Answer {
  season: string;
  sites: Site[];
  stations: (Omit<Station, 'site'> & { site: number })[];
}

interface BroadcastStore {
  /** Ordenadas por frecuencia; `null` hasta que llegan. */
  stations: Station[] | null;
  error: string | null;
  /** Cuántas partes de la página las están mostrando. */
  users: number;
}

export const useBroadcasts = create<BroadcastStore>(() => ({ stations: null, error: null, users: 0 }));

/** Los horarios cambian casi siempre en múltiplos de cinco minutos. */
const EVERY = 5 * 60_000;
let timer: ReturnType<typeof setTimeout> | undefined;

async function load() {
  clearTimeout(timer);
  try {
    const a = await call<Answer>('GET', '/api/v2/broadcasts');
    const stations = a.stations.map((s) => ({ ...s, site: a.sites[s.site] })).sort((x, y) => x.freq_hz - y.freq_hz);
    useBroadcasts.setState({ stations, error: null });
  } catch (e) {
    useBroadcasts.setState({ error: e instanceof ApiError ? e.message : String(e) });
  }
  clearTimeout(timer);
  if (useBroadcasts.getState().users > 0) timer = setTimeout(() => void load(), EVERY - (Date.now() % EVERY) + 2000);
}

/** Mantiene la lista al día mientras `on`. Devuelve las emisoras, o `null` si no hay que mostrarlas. */
export function useStations(on: boolean): Station[] | null {
  const stations = useBroadcasts((s) => s.stations);
  useEffect(() => {
    if (!on) return;
    useBroadcasts.setState((s) => ({ users: s.users + 1 }));
    if (useBroadcasts.getState().users === 1) void load();
    return () => {
      useBroadcasts.setState((s) => ({ users: s.users - 1 }));
      if (useBroadcasts.getState().users === 0) clearTimeout(timer);
    };
  }, [on]);
  return on ? stations : null;
}

const names = new Map<string, Intl.DisplayNames>();
function displayName(lang: Lang, type: 'language' | 'region', code: string): string | undefined {
  const key = `${lang}/${type}`;
  let n = names.get(key);
  if (!n) names.set(key, (n = new Intl.DisplayNames(lang, { type, fallback: 'none' })));
  try {
    return n.of(code);
  } catch {
    return undefined;
  }
}

const regionName = (code: string, lang: Lang) =>
  /^[A-Z]{2}$/.test(code) ? (displayName(lang, 'region', code) ?? code) : code;

/** Textos de una emisora en el idioma elegido. */
export function useStationText() {
  const t = useT();
  const lang = useLang((s) => s.lang);
  return {
    languages: (s: Station) =>
      s.languages.map(([code, name]) => t.stations.kinds[name] ?? (code && displayName(lang, 'language', code)) ?? name).join(', '),
    /** «hacia Brasil»; vacío si no se sabe. */
    target: (s: Station) =>
      s.area ? t.stations.towards(area(s.area, t)) : s.towards ? t.stations.towards(regionName(s.towards, lang)) : '',
    site: (s: Site) => [s.name, regionName(s.country, lang)].filter(Boolean).join(', '),
    hours: (s: Station) => (s.from === '0000' && s.to === '0000' ? t.stations.allDay : `${clock(s.from)}–${clock(s.to)} UTC`),
  };
}

const clock = (s: string) => `${s.slice(0, 2)}:${s.slice(2)}`;

function area(code: string, t: Dict): string {
  const { areas, sides, side } = t.stations;
  if (areas[code]) return areas[code];
  // `SAs` = sur de Asia.
  if (/^[CENSW][A-Z]/.test(code) && areas[code.slice(1)]) return side(sides[code[0]], areas[code.slice(1)]);
  return code;
}

/** Las que transmiten en una misma frecuencia van juntas. */
export interface Channel {
  freq_hz: number;
  mode: ModeName;
  name: string;
  stations: Station[];
}

export function byChannel(stations: Station[], lo: number, hi: number): Channel[] {
  const out: Channel[] = [];
  for (const s of stations) {
    if (s.freq_hz < lo || s.freq_hz > hi) continue;
    const last = out[out.length - 1];
    if (last?.freq_hz === s.freq_hz) last.stations.push(s);
    else out.push({ freq_hz: s.freq_hz, mode: s.mode, name: s.station, stations: [s] });
  }
  for (const c of out) {
    const more = new Set(c.stations.map((s) => s.station)).size - 1;
    if (more > 0) c.name = `${c.name} +${more}`;
  }
  return out;
}
