// Los datos de una radiosonda, en el idioma elegido. Los usan el panel y el mapa.
import type { Dict } from './i18n';
import { locale } from './i18n';
import type { SondeInfo } from './protocol';

export const num = (v: number, digits = 0) =>
  // Sin el signo de «−0».
  (Number(v.toFixed(digits)) || 0).toLocaleString(locale(), { minimumFractionDigits: digits, maximumFractionDigits: digits });

/** Altura, si sube o baja, velocidad y rumbo. */
export function sondeFlight(s: SondeInfo, t: Dict): string {
  const climb = s.climb_ms ?? 0;
  return [
    `${num(s.altitude_m)} m`,
    Math.abs(climb) >= 0.5 && `${climb > 0 ? '↑' : '↓'} ${num(Math.abs(climb), 1)} m/s`,
    s.speed_kmh != null && `${num(s.speed_kmh)} km/h`,
    s.course != null && (s.speed_kmh ?? 0) >= 1 && t.ais.course(Math.round(s.course)),
    s.max_altitude_m - s.altitude_m >= 100 && t.sondes.highest(num(s.max_altitude_m)),
  ]
    .filter(Boolean)
    .join(' · ');
}

/** Lo que miden sus sensores. */
export function sondeSensors(s: SondeInfo, t: Dict): string {
  return [
    s.temperature_c != null && `${num(s.temperature_c, 1)} °C`,
    s.humidity != null && t.sondes.humidity(num(s.humidity)),
    s.pressure_hpa != null && `${num(s.pressure_hpa, 1)} hPa`,
  ]
    .filter(Boolean)
    .join(' · ');
}
