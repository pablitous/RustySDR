// Paletas de la cascada: 256 colores RGBA, del ruido a la señal más fuerte.

type Rgb = [number, number, number];
/** Colores repartidos parejo, o con su posición (0 a 1). */
type Stops = Rgb[] | [number, Rgb][];

const PALETTES = {
  /** De azul oscuro a amarillo y blanco. */
  rusty: [
    [0.0, [8, 10, 24]],
    [0.25, [20, 40, 120]],
    [0.45, [30, 140, 190]],
    [0.65, [80, 210, 120]],
    [0.82, [250, 220, 60]],
    [1.0, [255, 255, 240]],
  ],
  turbo: [
    [48, 18, 59],
    [70, 107, 227],
    [40, 187, 236],
    [49, 242, 153],
    [162, 252, 60],
    [237, 208, 58],
    [251, 128, 34],
    [210, 49, 5],
    [122, 4, 3],
  ],
  viridis: [
    [68, 1, 84],
    [72, 40, 120],
    [62, 74, 137],
    [49, 104, 142],
    [38, 130, 142],
    [31, 158, 137],
    [53, 183, 121],
    [110, 206, 88],
    [181, 222, 43],
    [253, 231, 37],
  ],
  inferno: [
    [0, 0, 4],
    [31, 12, 72],
    [85, 15, 109],
    [136, 34, 106],
    [186, 54, 85],
    [227, 89, 51],
    [249, 140, 10],
    [249, 201, 50],
    [252, 255, 164],
  ],
  ice: [
    [2, 6, 16],
    [8, 38, 84],
    [22, 92, 160],
    [84, 168, 220],
    [190, 228, 246],
    [255, 255, 255],
  ],
  gray: [
    [0, 0, 0],
    [255, 255, 255],
  ],
  paper: [
    [255, 255, 255],
    [214, 224, 236],
    [96, 128, 170],
    [30, 52, 98],
    [8, 12, 28],
  ],
  green: [
    [0, 6, 2],
    [2, 52, 20],
    [16, 140, 58],
    [90, 236, 120],
    [232, 255, 236],
  ],
  amber: [
    [8, 4, 0],
    [66, 32, 0],
    [170, 94, 4],
    [252, 178, 40],
    [255, 246, 214],
  ],
  red: [
    [6, 0, 0],
    [58, 6, 6],
    [146, 20, 18],
    [236, 70, 54],
    [255, 206, 190],
  ],
} satisfies Record<string, Stops>;

export type PaletteName = keyof typeof PALETTES;
export const PALETTE_NAMES = Object.keys(PALETTES) as PaletteName[];

const stopsOf = (name: PaletteName): [number, Rgb][] =>
  (PALETTES[name] as Stops).map((s, i, all) => (s.length === 2 ? s : [i / (all.length - 1), s]));

export function buildPalette(name: PaletteName): Uint8Array {
  const stops = stopsOf(name);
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

/** La paleta como degradé de CSS, para mostrarla en el selector. */
export const paletteGradient = (name: PaletteName) =>
  `linear-gradient(90deg, ${stopsOf(name)
    .map(([t, c]) => `rgb(${c.join(' ')}) ${Math.round(t * 100)}%`)
    .join(', ')})`;
