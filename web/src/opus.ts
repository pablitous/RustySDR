// Decodificador de Opus. El del navegador (WebCodecs) solo anda por https: este es la biblioteca oficial
// compilada a WebAssembly, y se descarga recién cuando el servidor manda Opus.
import type { OpusDecoder } from 'opus-decoder';

type Rate = 8000 | 12000 | 16000 | 24000 | 48000;

class OpusPlayer {
  private decoder: OpusDecoder<Rate> | null = null;
  private rate = 0;

  start(rate: number) {
    this.stop();
    this.rate = rate;
    void this.load(rate);
  }

  private async load(rate: number) {
    try {
      const { OpusDecoder } = await import('opus-decoder');
      const decoder = new OpusDecoder({
        sampleRate: rate as Rate,
        channels: 1,
        streamCount: 1,
        coupledStreamCount: 0,
        channelMappingTable: [0],
      });
      await decoder.ready;
      // Mientras se cargaba pudo cambiar el modo.
      if (this.rate === rate && !this.decoder) this.decoder = decoder;
      else decoder.free();
    } catch (e) {
      console.error('Opus', e);
    }
  }

  private stop() {
    this.decoder?.free();
    this.decoder = null;
  }

  /** `null` mientras se carga: ese audio se pierde. */
  decode(packet: Uint8Array): Float32Array | null {
    if (!this.decoder) return null;
    const { channelData, samplesDecoded } = this.decoder.decodeFrame(packet);
    return samplesDecoded ? channelData[0].slice(0, samplesDecoded) : null;
  }
}

export const opusPlayer = new OpusPlayer();
