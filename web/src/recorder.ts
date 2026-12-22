// Grabación de lo que se escucha, en este navegador: al terminar se descarga un archivo.
import { create } from 'zustand';
import { prepareEncoder, type Encoder, type MakeEncoder, type RecordFormat } from './encoders';
import { t as tNow } from './i18n';
import { useApp } from './store';
import { MODE_LABELS } from './tuning';

/** Con más que esto se cierra el archivo y se empieza otro (unas 8 horas, o 2 en FM comercial). */
const MAX_SAMPLES = 350e6;

interface RecorderStore {
  on: boolean;
  /** Segundos grabados. */
  seconds: number;
}

export const useRecorder = create<RecorderStore>(() => ({ on: false, seconds: 0 }));

class Recorder {
  private make: MakeEncoder | null = null;
  private encoder: Encoder | null = null;
  private samples = 0;
  private rate = 0;
  private name = '';
  private starting = false;

  async start(format: RecordFormat) {
    if (this.starting) return;
    this.starting = true;
    try {
      this.make = await prepareEncoder(format);
    } catch {
      useApp.getState().set({ error: tNow().record.fallback(format.toUpperCase()) });
      this.make = await prepareEncoder('wav');
    }
    this.starting = false;
    useRecorder.setState({ on: true, seconds: 0 });
  }

  stop() {
    this.save();
    useRecorder.setState({ on: false, seconds: 0 });
  }

  /** Llega audio (−1 a 1), antes del volumen: el silencio de la página no afecta la grabación. */
  push(audio: Float32Array, rate: number) {
    if (!useRecorder.getState().on || !this.make) return;
    // Un archivo tiene una sola tasa: al pasar a FM comercial, o volver, sigue en otro.
    if (this.encoder && (rate !== this.rate || this.samples > MAX_SAMPLES)) this.save();
    if (!this.encoder) {
      this.rate = rate;
      this.name = fileName();
      this.encoder = this.make(rate);
    }
    const out = new Int16Array(audio.length);
    for (let i = 0; i < audio.length; i++) out[i] = Math.max(-1, Math.min(1, audio[i])) * 32767;
    this.encoder.push(out);
    this.samples += out.length;
    const seconds = Math.floor(this.samples / rate);
    if (seconds !== useRecorder.getState().seconds) useRecorder.setState({ seconds });
  }

  private save() {
    const { encoder, name } = this;
    this.encoder = null;
    this.samples = 0;
    encoder?.finish().then(
      (file) => {
        const url = URL.createObjectURL(file);
        const a = document.createElement('a');
        a.href = url;
        a.download = `${name}.${encoder.extension}`;
        a.click();
        setTimeout(() => URL.revokeObjectURL(url), 60_000);
      },
      () => useApp.getState().set({ error: tNow().record.failed }),
    );
  }
}

/** Hora UTC, frecuencia y modo: `RustySDR_20261222_031500Z_14074.0kHz_USB`. */
function fileName() {
  const { rx, tunedOffset, mode } = useApp.getState();
  const time = new Date().toISOString().slice(0, 19).replace(/[-:]/g, '').replace('T', '_');
  const khz = (((rx?.center_hz ?? 0) + tunedOffset) / 1e3).toFixed(1);
  return `RustySDR_${time}Z_${khz}kHz_${MODE_LABELS[mode].replace(/[^\w-]+/g, '-')}`;
}

export const recorder = new Recorder();
