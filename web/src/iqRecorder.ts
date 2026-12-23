// Grabación de IQ crudo: llega del servidor ya cortado y centrado, y al terminar se descarga un WAV de dos
// canales (I y Q) que abren SDR#, SDR++, HDSDR, GNU Radio y otros.
import { create } from 'zustand';
import { t as tNow } from './i18n';
import { useApp } from './store';

/** Anchos para elegir (kHz): son también las muestras por segundo del archivo. */
export const IQ_WIDTHS = [12, 24, 48, 96, 192, 384, 768];

/** Megabytes por minuto con ese ancho. */
export const iqMegabytes = (khz: number) => (khz * 4 * 60) / 1000;

/** Al llegar a esto se cierra el archivo y se empieza otro. */
const MAX_BYTES = 1e9;
/** Cada tanto lo recibido pasa a un `Blob`, que el navegador puede dejar en el disco. */
const PACK_BYTES = 8e6;

interface IqStore {
  on: boolean;
  /** Segundos grabados. */
  seconds: number;
  /** Frecuencia que se graba, aunque después se sintonice otra. */
  freq: number;
  khz: number;
}

export const useIqRecorder = create<IqStore>(() => ({ on: false, seconds: 0, freq: 0, khz: 48 }));

interface IqFile {
  freq: number;
  rate: number;
  time: number;
  parts: Blob[];
  loose: Uint8Array<ArrayBuffer>[];
  looseBytes: number;
  bytes: number;
  gaps: number;
}

class IqRecorder {
  private file: IqFile | null = null;
  /** Segundos de los archivos ya cerrados. */
  private before = 0;

  /** Lo que se pide al servidor lo manda la conexión; acá se prepara para recibirlo. */
  prepare(freq: number, khz: number) {
    this.before = 0;
    useIqRecorder.setState({ on: true, seconds: 0, freq, khz });
  }

  /** El servidor empezó a mandar, o siguió con otro momento o con otra banda. */
  begin(freq: number, rate: number, time: number) {
    this.save();
    if (!useIqRecorder.getState().on) return;
    this.file = { freq, rate, time, parts: [], loose: [], looseBytes: 0, bytes: 0, gaps: 0 };
  }

  push(data: Uint8Array, gap: boolean) {
    const f = this.file;
    if (!f) return;
    if (gap) f.gaps++;
    // La memoria del mensaje no se reusa, pero incluye la cabecera: se copia solo lo que sirve.
    f.loose.push(new Uint8Array(data));
    f.looseBytes += data.length;
    f.bytes += data.length;
    if (f.looseBytes > PACK_BYTES) {
      f.parts.push(new Blob(f.loose));
      f.loose = [];
      f.looseBytes = 0;
    }
    const length = f.bytes / 4 / f.rate;
    const seconds = Math.floor(this.before + length);
    if (seconds !== useIqRecorder.getState().seconds) useIqRecorder.setState({ seconds });
    if (f.bytes > MAX_BYTES) this.begin(f.freq, f.rate, f.time + Math.round(length * 1000));
  }

  end() {
    this.save();
    useIqRecorder.setState({ on: false, seconds: 0 });
  }

  private save() {
    const f = this.file;
    this.file = null;
    if (!f) return;
    const length = f.bytes / 4 / f.rate;
    this.before += length;
    // Un pedacito entre dos cambios de banda seguidos no sirve para nada.
    if (length < 0.5) return;
    const url = URL.createObjectURL(new Blob([header(f), ...f.parts, ...f.loose], { type: 'audio/wav' }));
    const a = document.createElement('a');
    a.href = url;
    a.download = fileName(f);
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
    if (f.gaps) useApp.getState().set({ error: tNow().iq.gaps(f.gaps) });
  }
}

/** `RustySDR_20261222_031500Z_14074000Hz_IQ.wav`: varios programas sacan la frecuencia de ahí. */
function fileName(f: IqFile) {
  const time = new Date(f.time).toISOString().slice(0, 19).replace(/[-:]/g, '').replace('T', '_');
  return `RustySDR_${time}Z_${f.freq}Hz_IQ.wav`;
}

/** Cabecera con el bloque `auxi`, donde HDSDR y otros leen la frecuencia y la hora. */
function header(f: IqFile): ArrayBuffer {
  const AUXI = 164;
  const v = new DataView(new ArrayBuffer(44 + 8 + AUXI));
  const text = (at: number, s: string) => new Uint8Array(v.buffer).set(Uint8Array.from(s, (c) => c.charCodeAt(0)), at);
  text(0, 'RIFF');
  v.setUint32(4, v.byteLength - 8 + f.bytes, true);
  text(8, 'WAVEfmt ');
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 2, true);
  v.setUint32(24, f.rate, true);
  v.setUint32(28, f.rate * 4, true);
  v.setUint16(32, 4, true);
  v.setUint16(34, 16, true);
  text(36, 'auxi');
  v.setUint32(40, AUXI, true);
  const when = (at: number, ms: number) => {
    const d = new Date(ms);
    [
      d.getUTCFullYear(), d.getUTCMonth() + 1, d.getUTCDay(), d.getUTCDate(),
      d.getUTCHours(), d.getUTCMinutes(), d.getUTCSeconds(), d.getUTCMilliseconds(),
    ].forEach((x, i) => v.setUint16(at + i * 2, x, true));
  };
  when(44, f.time);
  when(60, f.time + (f.bytes / 4 / f.rate) * 1000);
  // Frecuencia central, muestras por segundo, frecuencia intermedia y ancho.
  v.setUint32(76, f.freq, true);
  v.setUint32(80, f.rate, true);
  v.setUint32(84, 0, true);
  v.setUint32(88, f.rate, true);
  text(44 + AUXI, 'data');
  v.setUint32(48 + AUXI, f.bytes, true);
  return v.buffer;
}

export const iqRecorder = new IqRecorder();
