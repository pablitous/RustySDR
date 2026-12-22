// Cascada en WebGL2. Cada fila llega como bytes (0–255) y se escribe en una textura circular:
// subir una fila cuesta lo mismo sin importar cuántas filas se muestran.
// Las placas de video limitan el ancho de una textura (muchas, a 16384): las filas más largas se
// reparten en varias capas.
// Al reducir muchos bins a un píxel el shader toma el máximo, para no perder señales angostas.

import { t } from './i18n';
import { canvas as colors } from './theme';

const VERT = `#version 300 es
in vec2 pos;
out vec2 uv;
void main() {
  uv = vec2(pos.x * 0.5 + 0.5, 0.5 - pos.y * 0.5);
  gl_Position = vec4(pos, 0.0, 1.0);
}`;

const FRAG = `#version 300 es
precision highp float;
precision highp sampler2DArray;
in vec2 uv;
out vec4 color;
uniform sampler2DArray rows; // R8: ancho × capas = bins, alto = filas guardadas
uniform sampler2D palette;   // RGBA 256x1
uniform int head;            // fila más reciente
uniform float visible;       // cuántas filas se muestran
uniform float binsPerPixel;  // cuántos bins caen en un píxel de pantalla
uniform float bins;
uniform float viewStart;     // zoom: fracción de la banda donde empieza la vista
uniform float viewSpan;      // zoom: fracción de la banda que se ve
uniform float levelLo;       // contraste: valor (0..1) que se pinta como el color más oscuro
uniform float levelHi;       // y como el más claro
void main() {
  ivec3 size = textureSize(rows, 0);
  // En enteros: con decimales, el redondeo mezclaba filas vecinas o caía fuera de la textura.
  int age = clamp(int(floor(uv.y * visible)), 0, size.y - 1);
  int row = (head - age + size.y) % size.y;
  float center = (viewStart + uv.x * viewSpan) * bins;
  float m = 0.0;
  int taps = int(clamp(ceil(binsPerPixel), 1.0, 128.0));
  for (int i = 0; i < taps; i++) {
    float x = center + ((float(i) + 0.5) / float(taps) - 0.5) * binsPerPixel;
    int bin = clamp(int(floor(x)), 0, int(bins) - 1);
    m = max(m, texelFetch(rows, ivec3(bin % size.x, row, bin / size.x), 0).r);
  }
  m = clamp((m - levelLo) / max(levelHi - levelLo, 0.01), 0.0, 1.0);
  color = texture(palette, vec2(m, 0.5));
}`;

export class WaterfallGl {
  private gl: WebGL2RenderingContext;
  private prog: WebGLProgram;
  private rowsTex: WebGLTexture;
  private bins = 0;
  /** Bins en cada capa de la textura. */
  private width = 0;
  private maxWidth: number;
  private height: number;
  private head = 0;
  private dirty = true;
  private viewStart = 0;
  private viewSpan = 1;
  private levelLo = 0;
  private levelHi = 1;
  private u: Record<string, WebGLUniformLocation | null> = {};

  constructor(
    private canvas: HTMLCanvasElement,
    height = 1024,
  ) {
    const gl = canvas.getContext('webgl2', { antialias: false, preserveDrawingBuffer: false });
    if (!gl) throw new Error(t().waterfall.noWebgl);
    this.gl = gl;
    this.maxWidth = gl.getParameter(gl.MAX_TEXTURE_SIZE) as number;
    this.height = Math.min(height, this.maxWidth);
    this.prog = this.link();
    gl.useProgram(this.prog);
    for (const name of [
      'rows',
      'palette',
      'head',
      'binsPerPixel',
      'bins',
      'visible',
      'viewStart',
      'viewSpan',
      'levelLo',
      'levelHi',
    ]) {
      this.u[name] = gl.getUniformLocation(this.prog, name);
    }

    const buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
    const loc = gl.getAttribLocation(this.prog, 'pos');
    gl.enableVertexAttribArray(loc);
    gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);

    gl.activeTexture(gl.TEXTURE1);
    const pal = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, pal);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, 256, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, colors.palette);
    this.params(gl.TEXTURE_2D, gl.LINEAR);
    gl.uniform1i(this.u.palette, 1);

    gl.activeTexture(gl.TEXTURE0);
    this.rowsTex = gl.createTexture()!;
    gl.uniform1i(this.u.rows, 0);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  }

  /** Cambia los colores, también de lo ya dibujado. */
  setPalette(palette: Uint8Array) {
    const gl = this.gl;
    gl.activeTexture(gl.TEXTURE1);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, 256, 1, gl.RGBA, gl.UNSIGNED_BYTE, palette);
    gl.activeTexture(gl.TEXTURE0);
    this.dirty = true;
  }

  private params(target: number, filter: number) {
    const gl = this.gl;
    gl.texParameteri(target, gl.TEXTURE_MIN_FILTER, filter);
    gl.texParameteri(target, gl.TEXTURE_MAG_FILTER, filter);
    gl.texParameteri(target, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(target, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  }

  private link(): WebGLProgram {
    const gl = this.gl;
    const sh = (type: number, src: string) => {
      const s = gl.createShader(type)!;
      gl.shaderSource(s, src);
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s) ?? 'shader');
      return s;
    };
    const p = gl.createProgram()!;
    gl.attachShader(p, sh(gl.VERTEX_SHADER, VERT));
    gl.attachShader(p, sh(gl.FRAGMENT_SHADER, FRAG));
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p) ?? 'link');
    return p;
  }

  /** Reinicia la textura si cambia la cantidad de bins (nuevo perfil o fft_size). */
  private ensure(bins: number) {
    if (bins === this.bins) return;
    const gl = this.gl;
    this.bins = bins;
    this.head = 0;
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, this.rowsTex);
    this.width = Math.min(bins, this.maxWidth);
    const layers = Math.ceil(bins / this.width);
    // Sin datos, WebGL la deja en cero.
    gl.texImage3D(gl.TEXTURE_2D_ARRAY, 0, gl.R8, this.width, this.height, layers, 0, gl.RED, gl.UNSIGNED_BYTE, null);
    this.params(gl.TEXTURE_2D_ARRAY, gl.NEAREST);
  }

  clear() {
    this.bins = 0;
  }

  pushRow(row: Uint8Array) {
    this.ensure(row.length);
    const gl = this.gl;
    this.head = (this.head + 1) % this.height;
    gl.bindTexture(gl.TEXTURE_2D_ARRAY, this.rowsTex);
    for (let from = 0, layer = 0; from < row.length; from += this.width, layer++) {
      const part = row.subarray(from, from + this.width);
      gl.texSubImage3D(gl.TEXTURE_2D_ARRAY, 0, 0, this.head, layer, part.length, 1, 1, gl.RED, gl.UNSIGNED_BYTE, part);
    }
    this.dirty = true;
  }

  /** Contraste: rango de valores (0..1) que ocupa toda la paleta. */
  setLevels(lo: number, hi: number) {
    if (Math.abs(lo - this.levelLo) < 1e-3 && Math.abs(hi - this.levelHi) < 1e-3) return;
    this.levelLo = lo;
    this.levelHi = hi;
    this.dirty = true;
  }

  /** Zoom: parte de la banda visible, en fracciones (0..1) del ancho total. */
  setView(start: number, span: number) {
    if (start === this.viewStart && span === this.viewSpan) return;
    this.viewStart = start;
    this.viewSpan = span;
    this.dirty = true;
  }

  /** Dibuja si hubo cambios; se llama desde requestAnimationFrame. */
  draw() {
    const { gl, canvas } = this;
    const dpr = window.devicePixelRatio || 1;
    const w = Math.round(canvas.clientWidth * dpr);
    const h = Math.round(canvas.clientHeight * dpr);
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
      this.dirty = true;
    }
    if (!this.dirty || this.bins === 0) return;
    this.dirty = false;
    gl.viewport(0, 0, w, h);
    gl.useProgram(this.prog);
    // Se muestran tantas filas como píxeles de alto tenga el canvas (1 fila = 1 píxel).
    const visible = Math.min(this.height, h);
    gl.uniform1i(this.u.head, this.head);
    gl.uniform1f(this.u.binsPerPixel, (this.bins * this.viewSpan) / w);
    gl.uniform1f(this.u.viewStart, this.viewStart);
    gl.uniform1f(this.u.viewSpan, this.viewSpan);
    gl.uniform1f(this.u.levelLo, this.levelLo);
    gl.uniform1f(this.u.levelHi, this.levelHi);
    gl.uniform1f(this.u.bins, this.bins);
    gl.uniform1f(this.u.visible, visible);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }
}
