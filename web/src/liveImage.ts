// La imagen (SSTV o fax) que se está recibiendo. Se dibuja acá, fuera de React, para que no se pierda
// si el panel se cierra a mitad de camino.

import type { ImageInfo } from './protocol';

export const imageUrl = (info: ImageInfo) => `/api/v2/images/${info.file}`;

class LiveImage {
  readonly canvas = document.createElement('canvas');
  private ctx = this.canvas.getContext('2d')!;
  private id = -1;
  /** El fax no dice cuántos renglones tiene: el lienzo crece a medida que llegan. */
  private grows = false;

  start(id: number, width: number, height: number) {
    this.id = id;
    this.grows = !height;
    this.canvas.width = width;
    this.canvas.height = height || 1;
    this.ctx.fillStyle = '#000';
    this.ctx.fillRect(0, 0, width, height);
  }

  /** Cambia el alto sin perder lo dibujado. */
  private grow(height: number) {
    const old = this.ctx.getImageData(0, 0, this.canvas.width, this.canvas.height);
    this.canvas.height = height;
    this.ctx.putImageData(old, 0, 0);
  }

  /** Dibuja renglones que llegaron (`payload`: el primero y los puntos en RGB) y devuelve hasta dónde va. */
  rows(id: number, payload: Uint8Array): number | null {
    const width = this.canvas.width;
    if (id !== this.id || payload.length < 2) return null;
    const y = payload[0] | (payload[1] << 8);
    const rgb = payload.subarray(2);
    const height = Math.floor(rgb.length / 3 / width);
    if (!height) return null;
    const img = this.ctx.createImageData(width, height);
    for (let i = 0, j = 0; j < img.data.length; i += 3, j += 4) {
      img.data[j] = rgb[i];
      img.data[j + 1] = rgb[i + 1];
      img.data[j + 2] = rgb[i + 2];
      img.data[j + 3] = 255;
    }
    if (this.grows && y + height > this.canvas.height) this.grow(y + height);
    this.ctx.putImageData(img, 0, y);
    return y + height;
  }

  /** Reemplaza lo dibujado por la versión final, ya enderezada. */
  finish(id: number, info: ImageInfo) {
    const img = new Image();
    img.onload = () => {
      if (id !== this.id) return;
      if (this.grows) {
        this.canvas.width = img.naturalWidth;
        this.canvas.height = img.naturalHeight;
      }
      this.ctx.drawImage(img, 0, 0);
    };
    img.src = imageUrl(info);
  }
}

export const liveImage = new LiveImage();
