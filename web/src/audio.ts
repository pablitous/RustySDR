// Reproducción de audio: un AudioContext a la misma tasa que envía el servidor
// (el navegador remuestrea a la placa de sonido) y un AudioWorklet con buffer anti-cortes.

/** Audio acumulado como máximo, en segundos. */
export const MAX_BUFFER_S = 0.6;

/**
 * Audio en espera de sonar, sin cortes. Va también adentro del AudioWorklet, así que no puede usar nada de afuera.
 * Por eso los campos van con `declare` y se inicializan en el constructor: si no, al compilar para Safari
 * viejo quedan a cargo de una función auxiliar que está afuera, y no se oye nada.
 */
class Queue {
  declare private queue: Float32Array[];
  declare private offset: number;
  declare private playing: boolean;
  declare buffered: number;
  declare played: number;
  declare private target: number;
  declare private max: number;

  constructor(rate: number, maxSeconds: number) {
    this.queue = [];
    this.offset = 0;
    this.playing = false;
    this.buffered = 0;
    this.played = 0;
    this.target = rate * 0.15; // 150 ms antes de empezar
    this.max = rate * maxSeconds; // con más que esto acumulado se descarta lo viejo
  }

  push(data: Float32Array) {
    this.queue.push(data);
    this.buffered += data.length;
    while (this.buffered > this.max && this.queue.length > 1) {
      this.buffered -= this.queue.shift()!.length - this.offset;
      this.offset = 0;
    }
  }

  fill(out: Float32Array) {
    if (!this.playing) {
      if (this.buffered < this.target) {
        out.fill(0);
        return;
      }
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
      if (this.offset >= cur.length) {
        this.queue.shift();
        this.offset = 0;
      }
    }
    if (i < out.length) {
      // Se vació: volver a llenar.
      out.fill(0, i);
      this.playing = false;
    }
  }
}

const WORKLET = `
const Queue = ${Queue.toString()};
class RsdrAudio extends AudioWorkletProcessor {
  constructor() {
    super();
    this.queue = new Queue(sampleRate, ${MAX_BUFFER_S});
    this.reported = 0;
    this.port.onmessage = (e) => this.queue.push(e.data);
  }
  process(_inputs, outputs) {
    // Para el panel de estado, unas 4 veces por segundo.
    if (currentTime - this.reported >= 0.25) {
      this.reported = currentTime;
      this.port.postMessage({ buffered: this.queue.buffered / sampleRate, played: this.queue.played });
      this.queue.played = 0;
    }
    this.queue.fill(outputs[0][0]);
    return true;
  }
}
registerProcessor('rsdr-audio', RsdrAudio);
`;

let workletUrl: string | null = null;

export class AudioPlayer {
  private ctx: AudioContext | null = null;
  private node: AudioNode | null = null;
  private send: ((samples: Float32Array) => void) | null = null;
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
    // Por http desde otro equipo los navegadores no habilitan AudioWorklet: queda la forma vieja, que
    // corre junto con la página.
    const node = ctx.audioWorklet ? await this.worklet(ctx) : this.fallback(ctx);
    const gain = ctx.createGain();
    gain.gain.value = this.volume;
    node.connect(gain).connect(ctx.destination);
    await ctx.resume();
    this.ctx = ctx;
    this.node = node;
    this.gain = gain;
    this.rate = rate;
  }

  private async worklet(ctx: AudioContext): Promise<AudioNode> {
    workletUrl ??= URL.createObjectURL(new Blob([WORKLET], { type: 'application/javascript' }));
    await ctx.audioWorklet.addModule(workletUrl);
    const node = new AudioWorkletNode(ctx, 'rsdr-audio', { outputChannelCount: [1] });
    node.port.onmessage = (e: MessageEvent<{ buffered: number; played: number }>) => {
      if (this.node !== node) return;
      this.buffered = e.data.buffered;
      this.played += e.data.played;
    };
    this.send = (samples) => node.port.postMessage(samples, [samples.buffer]);
    return node;
  }

  private fallback(ctx: AudioContext): AudioNode {
    const queue = new Queue(ctx.sampleRate, MAX_BUFFER_S);
    // Unos 85 ms por vez: más corto se corta mientras la página dibuja.
    const node = ctx.createScriptProcessor(ctx.sampleRate > 16_000 ? 4096 : 1024, 1, 1);
    node.onaudioprocess = (e) => {
      queue.fill(e.outputBuffer.getChannelData(0));
      if (this.node !== node) return;
      this.buffered = queue.buffered / ctx.sampleRate;
      this.played += queue.played;
      queue.played = 0;
    };
    this.send = (samples) => queue.push(samples);
    return node;
  }

  get sampleRate() {
    return this.rate;
  }

  get running() {
    return this.ctx?.state === 'running';
  }

  push(samples: Float32Array) {
    this.send?.(samples);
  }

  setVolume(v: number) {
    this.volume = v;
    if (this.gain && this.ctx) this.gain.gain.setTargetAtTime(v, this.ctx.currentTime, 0.02);
  }

  async stop() {
    const ctx = this.ctx;
    this.ctx = null;
    this.node = null;
    this.send = null;
    this.gain = null;
    this.rate = 0;
    this.buffered = 0;
    if (ctx) await ctx.close();
  }
}

export const audioPlayer = new AudioPlayer();
