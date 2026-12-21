// Paleta de la cascada: 256 colores RGBA, de azul oscuro (ruido) a amarillo/blanco (señal fuerte).
const stops: [number, [number, number, number]][] = [
  [0.0, [8, 10, 24]],
  [0.25, [20, 40, 120]],
  [0.45, [30, 140, 190]],
  [0.65, [80, 210, 120]],
  [0.82, [250, 220, 60]],
  [1.0, [255, 255, 240]],
];

export function buildPalette(): Uint8Array {
  const out = new Uint8Array(256 * 4);
  for (let i = 0; i < 256; i++) {
    const t = i / 255;
    let k = 0;
    while (k < stops.length - 2 && t > stops[k + 1][0]) k++;
    const [t0, c0] = stops[k];
    const [t1, c1] = stops[k + 1];
    const f = (t - t0) / (t1 - t0);
    for (let j = 0; j < 3; j++) out[i * 4 + j] = Math.round(c0[j] + (c1[j] - c0[j]) * f);
    out[i * 4 + 3] = 255;
  }
  return out;
}

/** El mismo color en CSS, para el espectro. */
export function paletteCss(p: Uint8Array, v: number): string {
  const i = Math.max(0, Math.min(255, v | 0)) * 4;
  return `rgb(${p[i]},${p[i + 1]},${p[i + 2]})`;
}
