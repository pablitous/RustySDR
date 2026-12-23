import type { Dict } from './i18n/es';

/** 145000000 → "145.000 000" (MHz con separación de miles, como en las radios). */
export function formatMHz(hz: number): string {
  const mhz = Math.floor(hz / 1e6);
  const rest = Math.round(hz - mhz * 1e6).toString().padStart(6, '0');
  return `${mhz}.${rest.slice(0, 3)} ${rest.slice(3)}`;
}

export function formatShort(hz: number): string {
  if (hz >= 1e9) return `${+(hz / 1e9).toFixed(3)} GHz`;
  if (hz >= 1e6) return `${+(hz / 1e6).toFixed(3)} MHz`;
  if (hz >= 1e3) return `${+(hz / 1e3).toFixed(2)} kHz`;
  return `${hz} Hz`;
}

/** Número de la escala: con los decimales que hagan falta para distinguirlo del de al lado, y en
 *  MHz aunque pase de 1 GHz, como el dial. */
export function formatScale(hz: number, step: number): string {
  const [unit, name] = hz >= 1e6 ? [1e6, 'MHz'] : [1e3, 'kHz'];
  const decimals = Math.max(0, Math.ceil(-Math.log10(step / unit) - 1e-9));
  return `${+(hz / unit).toFixed(decimals)} ${name}`;
}

const two = (n: number) => String(n).padStart(2, '0');

/** La hora de quien mira, «HH:MM». */
export function clock(ms: number) {
  const d = new Date(ms);
  return `${two(d.getHours())}:${two(d.getMinutes())}`;
}

/** Una hora UTC («HH:MM») en la hora de quien mira. */
export function localTime(utc: string) {
  const [h, m] = utc.split(':').map(Number);
  return clock(new Date().setUTCHours(h, m, 0, 0));
}

/** Nombre de la banda (las de radioaficionados van en metros; la marina, traducida). */
export const bandLabel = (band: string | null | undefined, t: Dict) =>
  band === 'VHF marina' ? t.map.marineVhf : band === 'VHF aérea' ? t.map.airVhf : (band ?? '');
