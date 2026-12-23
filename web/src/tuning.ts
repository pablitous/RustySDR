import type { AnalogMode, DigitalMode, ModeName } from './protocol';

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
    default:
      return isDigital(mode) ? DIGITAL[mode].step : 100;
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

/** Los modos digitales. Para sumar uno en la web alcanza con su fila (y su nombre en `protocol.ts`). */
export const DIGITAL: Record<
  DigitalMode,
  {
    label: string;
    /** Con qué panel se muestran los mensajes. */
    panel: 'wsjt' | 'aprs' | 'ais' | 'text' | 'image' | 'call' | 'pager' | 'plane' | 'acars' | 'sensor' | 'sonde' | 'lora' | 'report' | 'skimmer';
    /** Paso de sintonía (Hz). */
    step: number;
    /** Duración del ciclo (ms), en los modos que decodifican por ciclos. */
    cycle?: number;
  }
> = {
  ft8: { label: 'FT8', panel: 'wsjt', step: 1_000, cycle: 15_000 },
  ft4: { label: 'FT4', panel: 'wsjt', step: 1_000, cycle: 7_500 },
  wspr: { label: 'WSPR', panel: 'wsjt', step: 1_000, cycle: 120_000 },
  jt65: { label: 'JT65', panel: 'wsjt', step: 1_000, cycle: 60_000 },
  jt9: { label: 'JT9', panel: 'wsjt', step: 1_000, cycle: 60_000 },
  q65: { label: 'Q65', panel: 'wsjt', step: 1_000, cycle: 30_000 },
  fst4: { label: 'FST4', panel: 'wsjt', step: 1_000, cycle: 15_000 },
  fst4w: { label: 'FST4W', panel: 'wsjt', step: 1_000, cycle: 120_000 },
  msk144: { label: 'MSK144', panel: 'wsjt', step: 1_000, cycle: 15_000 },
  js8: { label: 'JS8', panel: 'wsjt', step: 1_000, cycle: 15_000 },
  packet: { label: 'APRS', panel: 'aprs', step: 5_000 },
  ais: { label: 'AIS', panel: 'ais', step: 25_000 },
  adsb: { label: 'ADS-B', panel: 'plane', step: 100_000 },
  uat: { label: 'UAT 978', panel: 'plane', step: 100_000 },
  acars: { label: 'ACARS', panel: 'acars', step: 25_000 },
  vdl2: { label: 'VDL2', panel: 'acars', step: 25_000 },
  hfdl: { label: 'HFDL', panel: 'acars', step: 1000 },
  sonde: { label: 'Sonde', panel: 'sonde', step: 10_000 },
  lora: { label: 'LoRa', panel: 'lora', step: 5_000 },
  ism: { label: 'ISM', panel: 'sensor', step: 10_000 },
  cwdecoder: { label: 'CW Decoder', panel: 'text', step: 10 },
  cwskimmer: { label: 'CW Skimmer', panel: 'skimmer', step: 1_000 },
  rttyskimmer: { label: 'RTTY Skimmer', panel: 'skimmer', step: 1_000 },
  rtty170: { label: 'RTTY 45/170', panel: 'text', step: 10 },
  rtty450: { label: 'RTTY 50/450', panel: 'text', step: 10 },
  rtty85: { label: 'RTTY 50/85', panel: 'text', step: 10 },
  bpsk31: { label: 'PSK31', panel: 'text', step: 10 },
  bpsk63: { label: 'PSK63', panel: 'text', step: 10 },
  navtex: { label: 'NAVTEX', panel: 'text', step: 10 },
  sstv: { label: 'SSTV USB', panel: 'image', step: 100 },
  sstvlsb: { label: 'SSTV LSB', panel: 'image', step: 100 },
  sstvfm: { label: 'SSTV FM', panel: 'image', step: 5_000 },
  fax: { label: 'Fax', panel: 'image', step: 100 },
  meteor: { label: 'Meteor LRPT', panel: 'image', step: 100_000 },
  dmr: { label: 'DMR', panel: 'call', step: 2_500 },
  ysf: { label: 'YSF', panel: 'call', step: 2_500 },
  dstar: { label: 'D-Star', panel: 'call', step: 2_500 },
  m17: { label: 'M17', panel: 'call', step: 2_500 },
  nxdn: { label: 'NXDN', panel: 'call', step: 6_250 },
  nxdn96: { label: 'NXDN 12.5k', panel: 'call', step: 12_500 },
  p25: { label: 'P25', panel: 'call', step: 12_500 },
  tetra: { label: 'TETRA', panel: 'call', step: 12_500 },
  pocsag: { label: 'POCSAG', panel: 'pager', step: 12_500 },
  flex: { label: 'FLEX', panel: 'pager', step: 12_500 },
  dsc: { label: 'DSC HF', panel: 'report', step: 100 },
  dscvhf: { label: 'DSC VHF', panel: 'report', step: 25_000 },
  selcal: { label: 'SELCAL AM', panel: 'report', step: 25_000 },
  selcalusb: { label: 'SELCAL USB', panel: 'report', step: 1_000 },
  tones: { label: 'DTMF/ZVEI', panel: 'report', step: 5_000 },
  eas: { label: 'EAS', panel: 'report', step: 25_000 },
};

const ANALOG_LABELS: Record<AnalogMode, string> = {
  am: 'AM',
  sam: 'SAM',
  nfm: 'NFM',
  wfm: 'WFM',
  usb: 'USB',
  lsb: 'LSB',
  cw: 'CW',
};

export const MODE_LABELS: Record<ModeName, string> = {
  ...ANALOG_LABELS,
  ...(Object.fromEntries(Object.entries(DIGITAL).map(([k, d]) => [k, d.label])) as Record<DigitalMode, string>),
};

export const isDigital = (m: ModeName): m is DigitalMode => m in DIGITAL;

/** Modos en los que tiene sentido correr el filtro respecto de la portadora. */
export const canShiftFilter = (m: ModeName) => !isDigital(m) && m !== 'wfm';

/** Ancho mínimo del filtro (Hz). */
const MIN_FILTER = 100;

/** Hasta dónde pueden llegar los bordes del filtro: lo que se oye en cada modo.
 *  USB y LSB no cruzan la portadora, porque del otro lado está la banda lateral opuesta. */
function filterLimits(mode: ModeName): [number, number] {
  switch (mode) {
    case 'lsb':
    case 'sstvlsb':
      return [-5_000, 0];
    case 'usb':
    case 'ft8':
    case 'ft4':
    case 'wspr':
    case 'jt65':
    case 'jt9':
    case 'q65':
    case 'fst4':
    case 'fst4w':
    case 'msk144':
    case 'js8':
    case 'fax':
    case 'sstv':
    case 'selcalusb':
    case 'hfdl':
      return [0, 5_000];
    case 'cw':
    case 'cwdecoder':
    case 'cwskimmer':
    case 'rttyskimmer':
    case 'rtty170':
    case 'rtty450':
    case 'rtty85':
    case 'bpsk31':
    case 'bpsk63':
    case 'navtex':
    case 'dsc':
      return [-650, 3_000];
    case 'am':
    case 'sam':
    case 'acars':
    case 'selcal':
      return [-5_000, 5_000];
    case 'wfm':
    case 'meteor':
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
