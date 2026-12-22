// Escáner: recorre los bookmarks (o todos los canales) de la banda visible y se queda donde hay señal.
//
// No hace falta sintonizar cada uno: la cascada ya trae el nivel de toda la banda, así que se miran
// todos a la vez, y solo se sintoniza el que tiene señal.
import { useBroadcasts } from './broadcasts';
import { create } from 'zustand';
import { connection } from './connection';
import { currentStep, useApp } from './store';
import { isDigital } from './tuning';
import type { ModeName } from './protocol';

export type ScanSource = 'marks' | 'mine' | 'channels';

interface ScanStore {
  on: boolean;
  source: ScanSource;
  /** Cuánto tiene que sobresalir del ruido (dB). */
  threshold: number;
  /** Cuántos lugares recorre. */
  count: number;
  /** Dónde se quedó, si hay señal. */
  holding: Channel | null;
}

export interface Channel {
  name: string;
  /** Respecto del centro del receptor. */
  offset: number;
  mode: ModeName;
  low: number;
  high: number;
}

/** Cuánto se espera, sin señal, antes de seguir (ms): entre dos que hablan hay pausas. */
const HANG = 3000;
/** Los que se saltearon a mano no se vuelven a mirar por este tiempo (ms). */
const SKIP = 120_000;
/** Peso de cada fila nueva en el promedio. */
const SMOOTH = 0.35;

const saved = localStorage.getItem('rustysdr.scan');
export const useScan = create<ScanStore>(() => ({
  on: false,
  source: saved === 'mine' || saved === 'channels' ? saved : 'marks',
  threshold: Number(localStorage.getItem('rustysdr.scanDb')) || 12,
  count: 0,
  holding: null,
}));

/** Potencia de la parte de la fila entre `from` y `to` Hz (respecto del centro), en dB. */
function level(row: Uint8Array, rate: number, dbPerStep: number, from: number, to: number): number {
  const bin = rate / row.length;
  const a = Math.max(0, Math.round((from + rate / 2) / bin));
  const b = Math.min(row.length, Math.max(a + 1, Math.round((to + rate / 2) / bin)));
  let sum = 0;
  for (let i = a; i < b; i++) sum += 10 ** ((row[i] * dbPerStep) / 10);
  return 10 * Math.log10(sum / Math.max(1, b - a) + 1e-9);
}

/** Ruido de fondo de toda la banda: el nivel que superan tres cuartos de los puntos. */
function noiseFloor(row: Uint8Array, dbPerStep: number): number {
  const hist = new Uint32Array(256);
  for (const v of row) hist[v]++;
  let left = row.length / 4;
  let v = 0;
  while (v < 255 && (left -= hist[v]) > 0) v++;
  return v * dbPerStep;
}

class Scanner {
  private channels: Channel[] = [];
  private levels: Float32Array = new Float32Array();
  /** Lugares que se saltearon a mano, y hasta cuándo. */
  private skipped: { at: Channel; until: number }[] = [];
  private next = 0;
  private rows = 0;
  private lastSignal = 0;
  private off: (() => void) | null = null;
  private profile = '';

  start(source: ScanSource) {
    this.stop();
    localStorage.setItem('rustysdr.scan', source);
    this.skipped = [];
    this.next = 0;
    this.build(source);
    useScan.setState({ on: true, source, holding: null });
    this.off = connection.onRow((row) => this.look(row));
  }

  stop() {
    this.off?.();
    this.off = null;
    useScan.setState({ on: false, holding: null });
  }

  setThreshold(threshold: number) {
    localStorage.setItem('rustysdr.scanDb', String(threshold));
    useScan.setState({ threshold });
  }

  /** Deja el de ahora y sigue con los demás. */
  skip() {
    const { holding } = useScan.getState();
    if (holding) this.skipped.push({ at: holding, until: Date.now() + SKIP });
    useScan.setState({ holding: null });
  }

  private build(source: ScanSource) {
    const s = useApp.getState();
    if (!s.rx) return;
    const { center_hz: center, sample_rate: rate } = s.rx;
    this.profile = `${s.rx.receiver}/${s.rx.profile}`;
    const filter = (mode: ModeName) => {
      const m = s.modes.find((x) => x.name === mode);
      return { low: m?.low_cut ?? -5000, high: m?.high_cut ?? 5000 };
    };
    const list: Channel[] = [];
    if (source === 'channels') {
      const mode = isDigital(s.mode) ? 'nfm' : s.mode;
      const step = Math.max(currentStep(s), 1000);
      const first = Math.ceil((center - rate * 0.47) / step) * step;
      for (let f = first; f <= center + rate * 0.47 && list.length < 5000; f += step)
        list.push({ name: '', offset: f - center, mode, ...filter(mode) });
    } else {
      const known = source === 'mine' ? s.bookmarks : [...s.bookmarks, ...(s.bandplan?.marks ?? []), ...broadcasters()];
      for (const b of known) {
        const offset = b.freq_hz - center;
        // Los digitales tienen señal siempre: el escáner es para lo que se escucha.
        if (Math.abs(offset) > rate * 0.47 || isDigital(b.mode)) continue;
        if (list.some((c) => Math.abs(c.offset - offset) < 500)) continue;
        list.push({ name: b.name, offset, mode: b.mode, ...filter(b.mode) });
      }
    }
    list.sort((a, b) => a.offset - b.offset);
    this.channels = list;
    this.levels = new Float32Array(list.length);
    this.rows = 0;
    useScan.setState({ count: list.length });
  }

  private look(row: Uint8Array) {
    const s = useApp.getState();
    const { threshold, holding, source } = useScan.getState();
    if (!s.rx) return;
    if (`${s.rx.receiver}/${s.rx.profile}` !== this.profile) {
      // Otra banda: se empieza de nuevo con lo que hay ahí.
      this.skipped = [];
      this.build(source);
      useScan.setState({ holding: null });
      return;
    }
    // Quien toca el dial quiere quedarse donde lo puso.
    if (holding && (Math.abs(s.tunedOffset - holding.offset) > 1 || s.mode !== holding.mode)) return this.stop();

    const rate = s.rx.sample_rate;
    const dbPerStep = (s.rx.db_max - s.rx.db_min) / 255;
    const floor = noiseFloor(row, dbPerStep);
    this.channels.forEach((c, i) => {
      const now = level(row, rate, dbPerStep, c.offset + c.low, c.offset + c.high) - floor;
      this.levels[i] += (now - this.levels[i]) * (this.rows ? SMOOTH : 1);
    });
    this.rows++;
    // Se espera a tener un promedio: un chasquido no es una señal.
    if (this.rows < 5) return;

    const now = Date.now();
    if (holding) {
      const i = this.channels.indexOf(holding);
      if (this.levels[i] >= threshold - 3) this.lastSignal = now;
      if (now - this.lastSignal < HANG) return;
      useScan.setState({ holding: null });
    }
    this.skipped = this.skipped.filter((s) => s.until > now);
    // Con los vecinos también: son la misma señal.
    const passed = (c: Channel) => this.skipped.some((s) => Math.abs(s.at.offset - c.offset) < c.high - c.low);
    const n = this.channels.length;
    for (let k = 0; k < n; k++) {
      let i = (this.next + k) % n;
      const c = this.channels[i];
      if (this.levels[i] < threshold || passed(c)) continue;
      // Una señal ancha enciende varios canales vecinos: el del medio es el más fuerte.
      const width = c.high - c.low;
      const near = (j: number) => this.channels[j] && this.channels[j].offset - c.offset < width;
      for (let j = i + 1; near(j); j++) if (this.levels[j] > this.levels[i]) i = j;
      const best = this.channels[i];
      if (passed(best)) continue;
      this.next = (i + 1) % n;
      this.lastSignal = now;
      useScan.setState({ holding: best });
      connection.tune(best.offset, best.mode);
      return;
    }
  }
}

/** Las emisoras al aire, si se están mostrando. */
function broadcasters() {
  const list = useApp.getState().showStations ? useBroadcasts.getState().stations : null;
  return (list ?? []).map((s) => ({ name: s.station, freq_hz: s.freq_hz, mode: s.mode }));
}

export const scanner = new Scanner();
