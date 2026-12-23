// Satélites y sus pases, como los calcula el servidor.
import { useEffect, useState } from 'react';
import { currentLang, type Lang } from './i18n';
import type { ModeName } from './protocol';
import { call } from './settings/api';

export interface SatelliteNow {
  norad: number;
  name: string;
  receive: boolean;
  downlinks: { freq: string; mode: ModeName }[];
  receiving: boolean;
  /** Lo que sigue falta hasta que se bajan las órbitas. */
  place: { lat: number; lon: number; alt_km: number } | null;
  azimuth: number | null;
  elevation: number | null;
  range_km: number | null;
  /** Por dónde va a pasar en la próxima vuelta: latitud y longitud, un punto por minuto. */
  track: [number, number][] | null;
  old: boolean;
}

export interface Pass {
  norad: number;
  name: string;
  start: number;
  peak: number;
  end: number;
  max_elevation: number;
  /** Azimut y elevación, a intervalos iguales. */
  path: [number, number][];
}

export interface Sky {
  now: number;
  located: boolean;
  receive: boolean;
  min_elevation: number;
  satellites: SatelliteNow[];
  passes: Pass[];
  problem: Record<Lang, string> | null;
}

/** Se renueva cada 15 segundos. `status` es el código del error, si hubo. */
export function useSky(enabled = true) {
  const [sky, setSky] = useState<Sky | null>(null);
  const [status, setStatus] = useState<number | null>(null);
  const [turn, setTurn] = useState(0);
  useEffect(() => {
    if (!enabled) return;
    let current = true;
    const load = () =>
      call<Sky>('GET', '/api/v2/satellites')
        .then((s) => {
          if (!current) return;
          setSky(s);
          setStatus(null);
        })
        .catch((e: { status?: number }) => current && setStatus(e.status ?? 0));
    void load();
    const id = setInterval(() => document.hidden || void load(), 15_000);
    return () => {
      current = false;
      clearInterval(id);
    };
  }, [enabled, turn]);
  return { sky, status, reload: () => setTurn((n) => n + 1) };
}

export const problemText = (s: Sky) => s.problem?.[currentLang()] ?? null;
