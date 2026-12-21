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
