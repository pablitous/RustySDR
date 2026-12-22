// Reproducción de audio: un AudioContext a la misma tasa que envía el servidor
// (el navegador remuestrea a la placa de sonido) y un AudioWorklet con buffer anti-cortes.

/** Audio acumulado como máximo, en segundos. */
export const MAX_BUFFER_S = 0.6;

const WORKLET = `
class RsdrAudio extends AudioWorkletProcessor {
  constructor() {
    super();
    this.queue = [];
    this.offset = 0;
    this.buffered = 0;
    this.playing = false;
    this.played = 0;
    this.reported = 0;
    this.target = sampleRate * 0.15;   // 150 ms antes de empezar
    this.max = sampleRate * ${MAX_BUFFER_S};       // más de 600 ms acumulados: se descarta lo viejo
    this.port.onmessage = (e) => {
      if (e.data === 'flush') { this.queue = []; this.offset = 0; this.buffered = 0; this.playing = false; return; }
      this.queue.push(e.data);
      this.buffered += e.data.length;
      while (this.buffered > this.max && this.queue.length > 1) {
        const old = this.queue.shift();
        this.buffered -= old.length - this.offset;
        this.offset = 0;
      }
    };
  }
  process(_inputs, outputs) {
    // Para el panel de estado, unas 4 veces por segundo.
    if (currentTime - this.reported >= 0.25) {
      this.reported = currentTime;
      this.port.postMessage({ buffered: this.buffered / sampleRate, played: this.played });
      this.played = 0;
    }
    const out = outputs[0][0];
    if (!this.playing) {
      if (this.buffered < this.target) { out.fill(0); return true; }
      this.playing = true;
    }
    let i = 0;
    while (i < out.length && this.queue.length) {
      const cur = this.queue[0];
      const n = Math.min(out.length - i, cur.length - this.offset);
      out.set(cur.subarray(this.offset, this.offset + n), i);
      i += n;
      this.offset += n;
      this.buffered -= n;
      this.played += n;
      if (this.offset >= cur.length) { this.queue.shift(); this.offset = 0; }
    }
    if (i < out.length) { out.fill(0, i); this.playing = false; } // se vació: volver a llenar
    return true;
  }
}
registerProcessor('rsdr-audio', RsdrAudio);
`;

let workletUrl: string | null = null;

export class AudioPlayer {
  private ctx: AudioContext | null = null;
  private node: AudioWorkletNode | null = null;
  private gain: GainNode | null = null;
  private rate = 0;
  private volume = 0.8;
  private starting: Promise<void> | null = null;
  /** Audio en espera, en segundos. */
  buffered = 0;
  /** Muestras reproducidas desde que se abrió la página (sin contar los silencios por falta de datos). */
  played = 0;

  /** Si el navegador deja sonar sin un clic. Algunos lo permiten al recargar una página que ya se estaba usando. */
  async allowed(): Promise<boolean> {
    const ctx = new AudioContext();
    // Si no lo permite, `resume` no contesta nunca.
    await Promise.race([ctx.resume().catch(() => {}), new Promise((done) => setTimeout(done, 700))]);
    const ok = ctx.state === 'running';
    void ctx.close().catch(() => {});
    return ok;
  }

  /** Debe llamarse desde un clic (política de reproducción automática de los navegadores). */
  async start(rate: number) {
    if (this.ctx && this.rate === rate) {
      await this.ctx.resume();
      return;
    }
    if (this.starting) await this.starting;
    this.starting = this.build(rate);
    await this.starting;
    this.starting = null;
  }

  private async build(rate: number) {
    await this.stop();
    const ctx = new AudioContext({ sampleRate: rate, latencyHint: 'interactive' });
    workletUrl ??= URL.createObjectURL(new Blob([WORKLET], { type: 'application/javascript' }));
    await ctx.audioWorklet.addModule(workletUrl);
    const node = new AudioWorkletNode(ctx, 'rsdr-audio', { outputChannelCount: [1] });
    node.port.onmessage = (e: MessageEvent<{ buffered: number; played: number }>) => {
      if (this.node !== node) return;
      this.buffered = e.data.buffered;
      this.played += e.data.played;
    };
    const gain = ctx.createGain();
    gain.gain.value = this.volume;
    node.connect(gain).connect(ctx.destination);
    await ctx.resume();
    this.ctx = ctx;
    this.node = node;
    this.gain = gain;
    this.rate = rate;
  }

  get sampleRate() {
    return this.rate;
  }

  get running() {
    return this.ctx?.state === 'running';
  }

  push(samples: Float32Array) {
    this.node?.port.postMessage(samples, [samples.buffer]);
  }

  setVolume(v: number) {
    this.volume = v;
    if (this.gain && this.ctx) this.gain.gain.setTargetAtTime(v, this.ctx.currentTime, 0.02);
  }

  async stop() {
    const ctx = this.ctx;
    this.ctx = null;
    this.node = null;
    this.gain = null;
    this.rate = 0;
    this.buffered = 0;
    if (ctx) await ctx.close();
  }
}

export const audioPlayer = new AudioPlayer();
