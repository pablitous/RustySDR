// Los formatos en los que se puede guardar una grabación. Todos reciben audio de un canal y 16 bits
// a medida que llega, así al parar el archivo ya está casi listo.

export const RECORD_FORMATS = ['wav', 'mp3', 'flac', 'opus'] as const;
export type RecordFormat = (typeof RECORD_FORMATS)[number];

export interface Encoder {
  extension: string;
  push(samples: Int16Array<ArrayBuffer>): void;
  finish(): Promise<Blob>;
}
export type MakeEncoder = (rate: number) => Encoder;

/** Lo que hace falta para grabar en ese formato, o un error si este navegador no puede. */
export async function prepareEncoder(format: RecordFormat): Promise<MakeEncoder> {
  switch (format) {
    case 'wav':
      return wav;
    case 'flac':
      return (rate) => new Flac(rate);
    case 'mp3': {
      const { Mp3Encoder } = await import('@breezystack/lamejs');
      return (rate) => mp3(new Mp3Encoder(1, rate, MP3_KBPS(rate)));
    }
    case 'opus': {
      if (typeof AudioEncoder === 'undefined') throw new Error('AudioEncoder');
      const { supported } = await AudioEncoder.isConfigSupported(opusConfig(48_000));
      if (!supported) throw new Error('opus');
      return (rate) => new Opus(rate);
    }
  }
}

const ascii = (s: string) => Uint8Array.from(s, (c) => c.charCodeAt(0));

// --- WAV ---

function wav(rate: number): Encoder {
  const chunks: Int16Array<ArrayBuffer>[] = [];
  return {
    extension: 'wav',
    push: (samples) => void chunks.push(samples),
    finish: async () => {
      const bytes = chunks.reduce((n, c) => n + c.byteLength, 0);
      const v = new DataView(new ArrayBuffer(44));
      const text = (at: number, s: string) => new Uint8Array(v.buffer).set(ascii(s), at);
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
      return new Blob([v.buffer, ...chunks], { type: 'audio/wav' });
    },
  };
}

// --- MP3 ---

/** Alcanza para que no se note la diferencia: 5 kHz de audio en casi todo, 15 kHz en FM comercial. */
const MP3_KBPS = (rate: number) => (rate > 24_000 ? 128 : 48);

function mp3(lame: { encodeBuffer(s: Int16Array): Uint8Array; flush(): Uint8Array }): Encoder {
  const parts: Uint8Array<ArrayBuffer>[] = [];
  // La biblioteca reusa su memoria: hay que copiar.
  const keep = (b: Uint8Array) => b.length && parts.push(new Uint8Array(b));
  return {
    extension: 'mp3',
    push: (samples) => void keep(lame.encodeBuffer(samples)),
    finish: async () => {
      keep(lame.flush());
      return new Blob(parts, { type: 'audio/mpeg' });
    },
  };
}

// --- FLAC (RFC 9639) ---

const FLAC_BLOCK = 4096;

const CRC8 = Uint8Array.from({ length: 256 }, (_, i) => {
  let c = i;
  for (let k = 0; k < 8; k++) c = (c << 1) ^ (c & 0x80 ? 0x07 : 0);
  return c;
});
const CRC16 = Uint16Array.from({ length: 256 }, (_, i) => {
  let c = i << 8;
  for (let k = 0; k < 8; k++) c = (c << 1) ^ (c & 0x8000 ? 0x8005 : 0);
  return c;
});

class Bits {
  /** Un bloque sin comprimir es lo más grande que se escribe. */
  readonly bytes = new Uint8Array(FLAC_BLOCK * 2 + 64);
  private at = 0;
  private acc = 0;
  private held = 0;

  /** Hasta 24 bits por vez. */
  put(value: number, bits: number) {
    this.acc = (this.acc << bits) | (value & ((1 << bits) - 1));
    this.held += bits;
    while (this.held >= 8) {
      this.held -= 8;
      this.bytes[this.at++] = this.acc >>> this.held;
    }
    this.acc &= (1 << this.held) - 1;
  }
  zeros(n: number) {
    for (; n > 16; n -= 16) this.put(0, 16);
    this.put(0, n);
  }
  /** Completa el último byte con ceros y devuelve lo escrito. */
  done() {
    if (this.held) this.put(0, 8 - this.held);
    return this.bytes.subarray(0, this.at);
  }
}

/** Sin pérdida: cada bloque se predice con las muestras anteriores y se guarda la diferencia. */
class Flac implements Encoder {
  readonly extension = 'flac';
  private parts: Uint8Array<ArrayBuffer>[] = [];
  private block = new Int16Array(FLAC_BLOCK);
  private filled = 0;
  private frames = 0;

  constructor(private rate: number) {}

  push(samples: Int16Array) {
    for (let i = 0; i < samples.length; ) {
      const n = Math.min(samples.length - i, FLAC_BLOCK - this.filled);
      this.block.set(samples.subarray(i, i + n), this.filled);
      this.filled += n;
      i += n;
      if (this.filled === FLAC_BLOCK) this.frame();
    }
  }

  async finish() {
    const total = this.frames * FLAC_BLOCK + this.filled;
    if (this.filled) this.frame();
    const head = new Uint8Array(42);
    const v = new DataView(head.buffer);
    head.set(ascii('fLaC'));
    head[4] = 0x80; // STREAMINFO, y no hay más bloques de datos
    head[7] = 34;
    v.setUint16(8, FLAC_BLOCK);
    v.setUint16(10, FLAC_BLOCK);
    // Tasa (20 bits), canales − 1 (3), bits − 1 (5) y total de muestras (36).
    v.setUint32(18, ((this.rate << 12) | (15 << 4) | Math.floor(total / 2 ** 32)) >>> 0);
    v.setUint32(22, total >>> 0);
    return new Blob([head, ...this.parts], { type: 'audio/flac' });
  }

  private frame() {
    const n = this.filled;
    const x = this.block;
    const out = new Bits();
    out.put(0xfff8, 16);
    out.put(n === FLAC_BLOCK ? 12 : 7, 4);
    out.put(12, 4); // la tasa, en kHz, va al final del encabezado
    out.put(0b0000_100_0, 8); // un canal, 16 bits
    utf8(this.frames++, (b) => out.put(b, 8));
    if (n !== FLAC_BLOCK) out.put(n - 1, 16);
    out.put(this.rate / 1000, 8);
    // Hasta acá son bytes enteros.
    out.put(out.done().reduce((c, b) => CRC8[c ^ b], 0), 8);
    subframe(out, x.subarray(0, n));
    const crc = out.done().reduce((c, b) => ((c << 8) & 0xffff) ^ CRC16[(c >> 8) ^ b], 0);
    out.put(crc, 16);
    this.parts.push(out.done().slice());
    this.filled = 0;
  }
}

/** El número de bloque se escribe como un carácter UTF-8. */
function utf8(n: number, put: (byte: number) => void) {
  if (n < 0x80) return put(n);
  let extra = 1;
  while (n >= 2 ** (5 * extra + 6)) extra++;
  put(((0xff00 >> (extra + 1)) & 0xff) | (n >> (6 * extra)));
  for (let i = extra - 1; i >= 0; i--) put(0x80 | ((n >> (6 * i)) & 0x3f));
}

function subframe(out: Bits, x: Int16Array) {
  const n = x.length;
  if (x.every((s) => s === x[0])) {
    out.put(0, 8);
    return out.put(x[0], 16);
  }
  // Predictores fijos: cada orden es la diferencia del anterior. Queda el de menor suma.
  let diff = Int32Array.from(x);
  let best = { order: 0, diff, sum: Infinity };
  for (let order = 0; order <= Math.min(4, n - 1); order++) {
    if (order) {
      const next = new Int32Array(n);
      for (let i = order; i < n; i++) next[i] = diff[i] - diff[i - 1];
      diff = next;
    }
    let sum = 0;
    for (let i = 4; i < n; i++) sum += Math.abs(diff[i]);
    if (sum < best.sum) best = { order, diff, sum };
  }
  const { order } = best;
  // Sin signo: 0, −1, 1, −2, 2…
  const u = best.diff.map((d) => (d << 1) ^ (d >> 31));

  // Cada parte del bloque tiene su propio parámetro de Rice.
  let plan = { split: 0, params: [] as number[], bits: Infinity };
  for (let split = 0; split <= 6 && n % (1 << split) === 0 && n >> split > order; split++) {
    const size = n >> split;
    const params: number[] = [];
    let bits = 6;
    for (let p = 0; p < 1 << split; p++) {
      const [from, to] = [p ? p * size : order, (p + 1) * size];
      let sum = 0;
      for (let i = from; i < to; i++) sum += u[i];
      const guess = Math.min(14, Math.max(0, Math.floor(Math.log2(sum / (to - from) + 1))));
      let [param, cost] = [0, Infinity];
      for (let k = Math.max(0, guess - 1); k <= Math.min(14, guess + 1); k++) {
        let c = 4 + (to - from) * (k + 1);
        for (let i = from; i < to; i++) c += u[i] >>> k;
        if (c < cost) [param, cost] = [k, c];
      }
      params.push(param);
      bits += cost;
    }
    if (bits < plan.bits) plan = { split, params, bits };
  }

  if (plan.bits + order * 16 >= n * 16) {
    out.put(1 << 1, 8); // no se puede achicar: va tal cual
    for (const s of x) out.put(s, 16);
    return;
  }
  out.put((8 | order) << 1, 8);
  for (let i = 0; i < order; i++) out.put(x[i], 16);
  out.put(0, 2);
  out.put(plan.split, 4);
  const size = n >> plan.split;
  plan.params.forEach((k, p) => {
    out.put(k, 4);
    for (let i = p ? p * size : order; i < (p + 1) * size; i++) {
      out.zeros(u[i] >>> k);
      out.put((1 << k) | (u[i] & ((1 << k) - 1)), k + 1);
    }
  });
}

// --- Opus, en un archivo OGG (RFC 7845) ---

/** `rate` es la tasa del audio original; al navegador siempre le llega a 48 kHz. */
const opusConfig = (rate: number): AudioEncoderConfig => ({
  codec: 'opus',
  sampleRate: 48_000,
  numberOfChannels: 1,
  bitrate: rate > 24_000 ? 96_000 : 32_000,
});

/**
 * Pasa el audio a 48 kHz, la tasa de Opus. El navegador también sabe hacerlo, pero el de Chrome
 * deforma el audio de 12 kHz.
 */
class Upsampler {
  private static readonly HALF = 16;
  private taps: Float32Array[];
  private past = new Float32Array(2 * Upsampler.HALF);

  constructor(private factor: number) {
    const half = Upsampler.HALF;
    // Un filtro (sinc con ventana de Hann) para cada muestra que se agrega entre dos.
    this.taps = Array.from({ length: factor }, (_, phase) =>
      Float32Array.from({ length: 2 * half }, (_, i) => {
        const x = i - half + 1 - phase / factor;
        const sinc = x === 0 ? 1 : Math.sin(Math.PI * x) / (Math.PI * x);
        return sinc * Math.cos((Math.PI * x) / (2 * half)) ** 2;
      }),
    );
  }

  /** Lo que sale viene atrasado `HALF` muestras de las que entran. */
  push(samples: Int16Array): Int16Array<ArrayBuffer> {
    const width = this.past.length;
    const x = new Float32Array(width + samples.length);
    x.set(this.past);
    x.set(samples, width);
    const out = new Int16Array(samples.length * this.factor);
    for (let i = 0; i < samples.length; i++) {
      this.taps.forEach((taps, phase) => {
        let sum = 0;
        for (let k = 0; k < width; k++) sum += taps[k] * x[i + 1 + k];
        out[i * this.factor + phase] = Math.max(-32768, Math.min(32767, Math.round(sum)));
      });
    }
    this.past = x.slice(samples.length);
    return out;
  }

  /** Muestras de salida que sobran al principio. */
  get delay() {
    return Upsampler.HALF * this.factor;
  }
  /** Lo que quedó adentro. */
  rest() {
    return this.push(new Int16Array(Upsampler.HALF));
  }
}

const OGG_CRC = Uint32Array.from({ length: 256 }, (_, i) => {
  let c = i << 24;
  for (let k = 0; k < 8; k++) c = (c << 1) ^ (c & 0x80000000 ? 0x04c11db7 : 0);
  return c;
});

/** Comprime el navegador; acá se arma el archivo. */
class Opus implements Encoder {
  readonly extension = 'ogg';
  private parts: Uint8Array<ArrayBuffer>[] = [];
  /** Lo que va en la próxima página: siempre queda algo, porque la última lleva una marca. */
  private packets: Uint8Array[] = [];
  private pages = 0;
  private serial = Math.floor(Math.random() * 2 ** 32);
  private up: Upsampler | null = null;
  private late = 0;
  /** Muestras entregadas y comprimidas, a 48 kHz. */
  private samples = 0;
  private coded = 0;
  private skip = 312;
  private failed: DOMException | null = null;
  private encoder: AudioEncoder;

  constructor(private rate: number) {
    this.encoder = new AudioEncoder({
      output: (chunk, info) => this.packet(chunk, info?.decoderConfig?.description),
      error: (e) => (this.failed = e),
    });
    this.encoder.configure(opusConfig(rate));
    if (rate !== 48_000) {
      this.up = new Upsampler(48_000 / rate);
      this.late = this.up.delay;
    }
  }

  push(samples: Int16Array<ArrayBuffer>) {
    this.encode(this.up ? this.up.push(samples) : samples);
  }

  private encode(all: Int16Array<ArrayBuffer>) {
    const samples = all.slice(this.late);
    this.late = Math.max(0, this.late - all.length);
    if (this.failed || !samples.length) return;
    const data = new AudioData({
      format: 's16',
      sampleRate: 48_000,
      numberOfFrames: samples.length,
      numberOfChannels: 1,
      timestamp: Math.round((this.samples / 48_000) * 1e6),
      data: samples,
    });
    this.encoder.encode(data);
    data.close();
    this.samples += samples.length;
  }

  async finish() {
    if (this.up) this.encode(this.up.rest());
    if (this.failed) throw this.failed;
    await this.encoder.flush();
    this.encoder.close();
    // La posición final dice cuántas muestras son de verdad: lo demás es relleno del último paquete.
    const end = this.skip + this.samples;
    this.page(this.packets, Math.min(end, this.coded), 4);
    return new Blob(this.parts, { type: 'audio/ogg' });
  }

  private packet(chunk: EncodedAudioChunk, description?: AllowSharedBufferSource) {
    if (!this.pages) this.headers(description);
    const data = new Uint8Array(chunk.byteLength);
    chunk.copyTo(data);
    // Una página por segundo.
    if (this.packets.length === 50) {
      this.page(this.packets, this.coded, 0);
      this.packets = [];
    }
    this.packets.push(data);
    this.coded += opusSamples(data);
  }

  private headers(description?: AllowSharedBufferSource) {
    let head = new Uint8Array(19);
    if (description) {
      const d = ArrayBuffer.isView(description)
        ? new Uint8Array(description.buffer, description.byteOffset, description.byteLength)
        : new Uint8Array(description);
      if (d.length >= 19) head = d.slice();
    }
    const v = new DataView(head.buffer);
    if (head[0]) this.skip = v.getUint16(10, true);
    else {
      head.set(ascii('OpusHead'));
      head[8] = 1;
      head[9] = 1;
      v.setUint16(10, this.skip, true);
      v.setUint32(12, this.rate, true);
    }
    this.page([head], 0, 2);
    const vendor = ascii('RustySDR');
    const tags = new Uint8Array(16 + vendor.length);
    tags.set(ascii('OpusTags'));
    new DataView(tags.buffer).setUint32(8, vendor.length, true);
    tags.set(vendor, 12);
    this.page([tags], 0, 0);
  }

  private page(packets: Uint8Array[], position: number, flags: number) {
    const lacing = packets.flatMap((p) => [...Array<number>(Math.floor(p.length / 255)).fill(255), p.length % 255]);
    const page = new Uint8Array(27 + lacing.length + packets.reduce((n, p) => n + p.length, 0));
    const v = new DataView(page.buffer);
    page.set(ascii('OggS'));
    page[5] = flags;
    v.setBigUint64(6, BigInt(position), true);
    v.setUint32(14, this.serial, true);
    v.setUint32(18, this.pages++, true);
    page[26] = lacing.length;
    page.set(lacing, 27);
    let at = 27 + lacing.length;
    for (const p of packets) {
      page.set(p, at);
      at += p.length;
    }
    let crc = 0;
    for (const b of page) crc = (crc << 8) ^ OGG_CRC[((crc >>> 24) ^ b) & 0xff];
    v.setUint32(22, crc >>> 0, true);
    this.parts.push(page);
  }
}

/** Cuánto dura un paquete, a 48 kHz: lo dice su primer byte. */
function opusSamples(p: Uint8Array): number {
  const config = p[0] >> 3;
  const frame =
    config < 12 ? [480, 960, 1920, 2880][config % 4] : config < 16 ? [480, 960][config % 2] : [120, 240, 480, 960][config % 4];
  const count = [1, 2, 2, p[1] & 0x3f][p[0] & 3];
  return frame * count;
}
