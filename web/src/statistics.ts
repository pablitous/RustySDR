// Estadísticas de lo que se oyó y de las visitas: el servidor manda un resumen por día (UTC).
import type { ModeName } from './protocol';
import { call } from './settings/api';

export interface Far {
  callsign: string;
  km: number;
  freq: number;
  time: number;
}

/** Lo que se oyó en un día en una banda y un modo. */
export interface Tally {
  band: string | null;
  mode: ModeName;
  messages: number;
  stations: number;
  /** Estaciones distintas en cada hora UTC. */
  hours: number[];
  far?: Far;
}

export interface Visits {
  visits: number;
  minutes: number;
  /** Minutos en cada hora UTC. */
  hours: number[];
  peak: number;
  profiles: Record<string, number>;
  modes: Record<string, number>;
}

export interface Day {
  /** Contado desde 1970. */
  day: number;
  stations: number;
  heard: Tally[];
  /** Solo para quien inició sesión. */
  visitors?: Visits;
}

export interface Statistics {
  enabled: boolean;
  today: number;
  /** El primero que hay guardado. */
  first: number | null;
  located: boolean;
  visitors: boolean;
  days: Day[];
}

const URL = '/api/v2/statistics';
export const getStatistics = (days: number) => call<Statistics>('GET', `${URL}?days=${days}`);
export const clearStatistics = () => call<unknown>('DELETE', URL);

const sum = (list: number[]) => list.reduce((a, b) => a + b, 0);

/** De las horas UTC a las de quien mira. */
export function toLocal(hours: number[]): number[] {
  const shift = Math.round(-new Date().getTimezoneOffset() / 60);
  return hours.map((_, i) => hours[(((i - shift) % 24) + 24) % 24]);
}

const add = (a: number[], b: number[]) => a.map((v, i) => v + b[i]);
const NONE = Array<number>(24).fill(0);

export interface Reception {
  /** Uno por día, desde el primero con datos hasta hoy. */
  days: { day: number; stations: number }[];
  messages: number;
  best: { day: number; stations: number } | null;
  bands: {
    band: string | null;
    /** Promedios de los días en que se oyó algo ahí. */
    perDay: number;
    hours: number[];
  }[];
  far: (Far & { band: string | null; mode: ModeName })[];
}

/** Resume los días, con todos los modos o con uno. */
export function reception(s: Statistics, range: number, mode: ModeName | null): Reception {
  const byDay = new Map(s.days.map((d) => [d.day, d]));
  const of = (d: Day | undefined) => (d?.heard ?? []).filter((t) => !mode || t.mode === mode);
  const days = [];
  for (let day = Math.max(s.today - range + 1, s.first ?? s.today); day <= s.today; day++) {
    const d = byDay.get(day);
    days.push({ day, stations: mode ? sum(of(d).map((t) => t.stations)) : (d?.stations ?? 0) });
  }
  const bands = new Map<string | null, { days: number; stations: number; hours: number[] }>();
  const far = new Map<string, Reception['far'][number]>();
  let messages = 0;
  for (const d of s.days) {
    const today = new Set<string | null>();
    for (const t of of(d)) {
      messages += t.messages;
      const key = `${t.band} ${t.mode}`;
      if (t.far && t.far.km > (far.get(key)?.km ?? -1)) far.set(key, { ...t.far, band: t.band, mode: t.mode });
      if (!t.stations) continue;
      const b = bands.get(t.band) ?? { days: 0, stations: 0, hours: NONE };
      bands.set(t.band, {
        days: b.days + (today.has(t.band) ? 0 : 1),
        stations: b.stations + t.stations,
        hours: add(b.hours, t.hours),
      });
      today.add(t.band);
    }
  }
  const best = days.reduce((a, b) => (b.stations > a.stations ? b : a), { day: 0, stations: 0 });
  return {
    days,
    messages,
    best: best.stations ? best : null,
    bands: [...bands]
      .map(([band, b]) => ({ band, perDay: b.stations / b.days, hours: toLocal(b.hours).map((v) => v / b.days) }))
      .sort((a, b) => b.perDay - a.perDay),
    far: [...far.values()].sort((a, b) => b.km - a.km),
  };
}

export interface Audience {
  days: { day: number; visits: number }[];
  visits: number;
  minutes: number;
  peak: number;
  hours: number[];
  profiles: [string, number][];
  modes: [string, number][];
}

export function audience(s: Statistics, range: number): Audience {
  const byDay = new Map(s.days.map((d) => [d.day, d.visitors]));
  const days = [];
  for (let day = Math.max(s.today - range + 1, s.first ?? s.today); day <= s.today; day++)
    days.push({ day, visits: byDay.get(day)?.visits ?? 0 });
  const all = s.days.flatMap((d) => (d.visitors ? [d.visitors] : []));
  const rank = (pick: (v: Visits) => Record<string, number>) => {
    const total = new Map<string, number>();
    for (const v of all) for (const [k, m] of Object.entries(pick(v))) total.set(k, (total.get(k) ?? 0) + m);
    return [...total].sort((a, b) => b[1] - a[1]);
  };
  return {
    days,
    visits: sum(all.map((v) => v.visits)),
    minutes: sum(all.map((v) => v.minutes)),
    peak: Math.max(0, ...all.map((v) => v.peak)),
    hours: toLocal(all.reduce((a, v) => add(a, v.hours), NONE)),
    profiles: rank((v) => v.profiles),
    modes: rank((v) => v.modes),
  };
}

/** Con muchos días no entra una barra por cada uno: se promedian por semana. */
export function weekly<T extends { day: number }>(days: T[], value: (d: T) => number) {
  const size = days.length > 100 ? 7 : 1;
  const out: { from: number; to: number; value: number }[] = [];
  for (let end = days.length; end > 0; end -= size) {
    const part = days.slice(Math.max(0, end - size), end);
    out.unshift({ from: part[0].day, to: part.at(-1)!.day, value: sum(part.map(value)) / part.length });
  }
  return out;
}
