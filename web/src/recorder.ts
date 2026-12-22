// Grabación de lo que se escucha, en este navegador: al terminar se descarga un WAV.
import { create } from 'zustand';
import { useApp } from './store';
import { MODE_LABELS } from './tuning';

/** Con más que esto se cierra el archivo y se empieza otro (unas 8 horas, o 2 en FM comercial). */
const MAX_BYTES = 700e6;

interface RecorderStore {
  on: boolean;
  /** Segundos grabados. */
  seconds: number;
}

export const useRecorder = create<RecorderStore>(() => ({ on: false, seconds: 0 }));

/** Archivo WAV de un canal y 16 bits. */
export function wavFile(chunks: Int16Array[], rate: number): Blob {
  const bytes = chunks.reduce((n, c) => n + c.byteLength, 0);
  const v = new DataView(new ArrayBuffer(44));
  const text = (at: number, s: string) => [...s].forEach((c, i) => v.setUint8(at + i, c.charCodeAt(0)));
  text(0, 'RIFF');
  v.setUint32(4, 36 + bytes, true);
  text(8, 'WAVEfmt ');
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 1, true);
  v.setUint32(24, rate, true);
  v.setUint32(28, rate * 2, true);
  v.setUint16(32, 2, true);
  v.setUint16(34, 16, true);
  text(36, 'data');
  v.setUint32(40, bytes, true);
  return new Blob([v.buffer, ...(chunks as Int16Array<ArrayBuffer>[])], { type: 'audio/wav' });
}

class Recorder {
  private chunks: Int16Array[] = [];
  private samples = 0;
  private rate = 0;
  private name = '';

  start() {
    this.reset();
    useRecorder.setState({ on: true, seconds: 0 });
  }

  stop() {
    this.save();
    useRecorder.setState({ on: false, seconds: 0 });
  }

  /** Llega audio (−1 a 1), antes del volumen: el silencio de la página no afecta la grabación. */
  push(audio: Float32Array, rate: number) {
    if (!useRecorder.getState().on) return;
    // Un WAV tiene una sola tasa: al pasar a FM comercial, o volver, sigue en otro archivo.
    if (this.samples && (rate !== this.rate || this.samples * 2 > MAX_BYTES)) this.save();
    if (!this.samples) {
      this.rate = rate;
      this.name = fileName();
    }
    const out = new Int16Array(audio.length);
    for (let i = 0; i < audio.length; i++) out[i] = Math.max(-1, Math.min(1, audio[i])) * 32767;
    this.chunks.push(out);
    this.samples += out.length;
    const seconds = Math.floor(this.samples / rate);
    if (seconds !== useRecorder.getState().seconds) useRecorder.setState({ seconds });
  }

  private save() {
    if (this.samples) {
      const url = URL.createObjectURL(wavFile(this.chunks, this.rate));
      const a = document.createElement('a');
      a.href = url;
      a.download = this.name;
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 60_000);
    }
    this.reset();
  }

  private reset() {
    this.chunks = [];
    this.samples = 0;
  }
}

/** Hora UTC, frecuencia y modo: `RustySDR_20261222_031500Z_14074.0kHz_USB.wav`. */
function fileName() {
  const { rx, tunedOffset, mode } = useApp.getState();
  const time = new Date().toISOString().slice(0, 19).replace(/[-:]/g, '').replace('T', '_');
  const khz = (((rx?.center_hz ?? 0) + tunedOffset) / 1e3).toFixed(1);
  return `RustySDR_${time}Z_${khz}kHz_${MODE_LABELS[mode].replace(/[^\w-]+/g, '-')}.wav`;
}

export const recorder = new Recorder();
