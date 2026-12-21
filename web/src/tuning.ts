import type { ModeName } from './protocol';

/** Paso de sintonía (Hz) para clic, rueda y flechas: el del perfil o, si no tiene, según el modo. */
export function tuningStep(mode: ModeName, profileStep?: number | null): number {
  if (profileStep) return profileStep;
  switch (mode) {
    case 'wfm':
      return 100_000;
    case 'nfm':
      return 5_000;
    case 'am':
    case 'sam':
      return 1_000;
    case 'ft8':
    case 'ft4':
    case 'wspr':
      return 1_000;
    case 'packet':
      return 5_000;
    case 'ais':
      return 25_000;
    default:
      return 100;
  }
}

/** Ajusta la frecuencia absoluta al paso (en vez del desplazamiento), como en una radio. */
export function snapOffset(center: number, offset: number, step: number): number {
  return Math.round((center + offset) / step) * step - center;
}

/** Pasos para elegir a mano (Hz). */
export const STEPS = [
  1, 10, 50, 100, 500, 1_000, 2_500, 5_000, 6_250, 8_330, 9_000, 10_000, 12_500, 25_000, 50_000, 100_000, 200_000,
];

export const MODE_LABELS: Record<ModeName, string> = {
  am: 'AM',
  sam: 'SAM',
  nfm: 'NFM',
  wfm: 'WFM',
  usb: 'USB',
  lsb: 'LSB',
  cw: 'CW',
  ft8: 'FT8',
  ft4: 'FT4',
  wspr: 'WSPR',
  packet: 'APRS',
  ais: 'AIS',
};

export const isDigital = (m: ModeName) => m === 'ft8' || m === 'ft4' || m === 'wspr' || m === 'packet' || m === 'ais';

/** Modos en los que tiene sentido correr el filtro respecto de la portadora. */
export const canShiftFilter = (m: ModeName) => !isDigital(m) && m !== 'wfm';

/** Ancho mínimo del filtro (Hz). */
const MIN_FILTER = 100;

/** Hasta dónde pueden llegar los bordes del filtro: lo que se oye en cada modo.
 *  USB y LSB no cruzan la portadora, porque del otro lado está la banda lateral opuesta. */
function filterLimits(mode: ModeName): [number, number] {
  switch (mode) {
    case 'lsb':
      return [-5_000, 0];
    case 'usb':
    case 'ft8':
    case 'ft4':
    case 'wspr':
      return [0, 5_000];
    case 'cw':
      return [-650, 3_000];
    case 'am':
    case 'sam':
      return [-5_000, 5_000];
    case 'wfm':
      return [-120_000, 120_000];
    default:
      return [-12_000, 12_000];
  }
}

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

/** Corre el filtro `delta` Hz sin cambiarle el ancho; se detiene en el límite del modo. */
export function shiftFilter(mode: ModeName, low: number, high: number, delta: number): [number, number] {
  const [min, max] = filterLimits(mode);
  const d = Math.round(clamp(delta, min - low, max - high));
  return [low + d, high + d];
}

/** Mueve un solo borde del filtro, sin pasarse del otro ni del límite del modo. */
export function moveEdge(mode: ModeName, low: number, high: number, edge: 'low' | 'high', to: number): [number, number] {
  const [min, max] = filterLimits(mode);
  return edge === 'low'
    ? [Math.round(clamp(to, min, high - MIN_FILTER)), high]
    : [low, Math.round(clamp(to, low + MIN_FILTER, max))];
}

/** Ensancha o angosta el filtro alrededor de su centro. */
export function scaleFilter(mode: ModeName, low: number, high: number, factor: number): [number, number] {
  const [min, max] = filterLimits(mode);
  const center = (low + high) / 2;
  const half = Math.max(MIN_FILTER, (high - low) * factor) / 2;
  return [Math.round(Math.max(min, center - half)), Math.round(Math.min(max, center + half))];
}

/** Zoom máximo: hasta que cada píxel muestre unos pocos bins de la FFT. */
export function maxZoom(fftSize: number): number {
  return Math.max(1, Math.min(64, Math.floor(fftSize / 128)));
}

/** Parte visible de la banda (desplazamientos en Hz respecto del centro) para un zoom dado. */
export function viewRange(sampleRate: number, zoom: number, viewCenter: number) {
  const span = sampleRate / zoom;
  const limit = (sampleRate - span) / 2;
  const center = Math.max(-limit, Math.min(limit, viewCenter));
  return { lo: center - span / 2, span, center };
}
