// Los íconos de la página: dibujos de línea en un cuadro de 24 × 24, de un solo color (el del texto
// que acompañan). Los del mapa para barcos y aviones, que giran con el rumbo, están en `map/icons.ts`.

const line = (d: string) => `<path d="${d}"/>`;
const solid = (d: string) => `<path d="${d}" fill="currentColor"/>`;
const ring = (x: number, y: number, r: number) => `<circle cx="${x}" cy="${y}" r="${r}"/>`;

/** Pensado para verse de 20 px: las líneas rectas caen justo en los píxeles. */
const SPEAKER = 'M3 9v6h4.2l5.4 4.8V4.2L7.2 9z';

const GLYPHS = {
  // Botones
  menu: line('M4 7h16M4 12h16M4 17h16'),
  status: line('M5 20v-7M12 20V4M19 20V9'),
  chart: line('M4 4v16h16M8 16v-4M12.5 16V7M17 16v-6.5'),
  map: line('M9 5 3 7v13l6-2 6 2 6-2V5l-6 2zM9 5v13M15 7v13'),
  settings:
    ring(12, 12, 3) +
    ring(12, 12, 6.8) +
    line('M12 2.5v2.7M12 18.8v2.7M2.5 12h2.7M18.8 12h2.7M5.3 5.3l1.9 1.9M16.8 16.8l1.9 1.9M5.3 18.7l1.9-1.9M16.8 7.2l1.9-1.9'),
  chat: line('M5 5h14a1.5 1.5 0 0 1 1.5 1.5v9A1.5 1.5 0 0 1 19 17h-8l-4.5 3.5V17H5a1.5 1.5 0 0 1-1.5-1.5v-9A1.5 1.5 0 0 1 5 5z'),
  colors: ring(12, 12, 8.5) + solid('M12 3.5a8.5 8.5 0 0 1 0 17z'),
  share: ring(18, 5, 3) + ring(6, 12, 3) + ring(18, 19, 3) + line('M8.6 10.5l6.8-4M8.6 13.5l6.8 4'),
  headphones: line('M4 15v-2.5a8 8 0 0 1 16 0V15M4 14h3.5v6H6a2 2 0 0 1-2-2zM20 14h-3.5v6H18a2 2 0 0 0 2-2z'),
  bookmark: line('M7 4h10v16l-5-4-5 4z'),
  sound: line(`${SPEAKER}M16.2 8.7a4.7 4.7 0 0 1 0 6.6M19 5.9a8.6 8.6 0 0 1 0 12.2`),
  muted: line(`${SPEAKER}M16.2 9.6l4.8 4.8M21 9.6l-4.8 4.8`),
  /** Un radar: gira entero, con el centro en el medio del cuadro. */
  scan: ring(12, 12, 9) + ring(12, 12, 1.5) + line('M12 10.5V3M12 7a5 5 0 1 0 5 5'),
  cassette: line('M3.5 6h17v12.5h-17zM8.5 18.5l1.2-3h4.6l1.2 3M8.5 11h7') + ring(8, 11, 1.6) + ring(16, 11, 1.6),
  download: line('M12 4v11M7 10.5l5 5 5-5M5 20h14'),
  trash: line('M4.5 7h15M9 7V4.5h6V7M6.5 7l1 13h9l1-13M10 11v5.5M14 11v5.5'),
  rewind: line('M4.5 5v5h5M4.9 10a8 8 0 1 1-.6 4.5M12 8v4.5l3 2'),
  play: solid('M7 5l12 7-12 7z'),
  stop: solid('M6.5 6.5h11v11h-11z'),
  edit: line('M4 20l1-4L16 5l3 3L8 19zM13.5 7.5l3 3'),
  close: line('M6 6l12 12M18 6 6 18'),
  warning: line('M12 4 2.8 20h18.4zM12 10v4.5M12 17.2v.1'),
  more: [5, 12, 19].map((x) => `<circle cx="${x}" cy="12" r="1" fill="currentColor"/>`).join(''),
  left: line('M20 12H5M11 6l-6 6 6 6'),
  right: line('M4 12h15M13 6l6 6-6 6'),
  up: line('M12 20V5M6 11l6-6 6 6'),
  down: line('M12 4v15M6 13l6 6 6-6'),
  previous: line('M15 5l-7 7 7 7'),
  next: line('M9 5l7 7-7 7'),
  expand: line('M5 9l7 7 7-7'),
  // Estaciones
  anchor: ring(12, 5.5, 2) + line('M12 7.5V20M8 11h8M4.5 13.5c0 4 3.5 6.5 7.5 6.5s7.5-2.5 7.5-6.5'),
  antenna: ring(12, 8, 1.6) + line('M8 4.5a5 5 0 0 0 0 7M16 4.5a5 5 0 0 1 0 7M11.3 9.5 7.5 21M12.7 9.5 16.5 21M9 17h6'),
  balloon: line('M9.5 16C8 14.5 5.5 12.5 5.5 9.5a6.5 6.5 0 0 1 13 0c0 3-2.5 5-4 6.5zM10 16v3M14 16v3M10 19h4v2.5h-4z'),
  bike: ring(6, 16, 3.5) + ring(18, 16, 3.5) + line('M6 16l4-7h5l3 7M10 9l3 7H6M15 9l-1-3h3'),
  box: line('M4 8l8-4 8 4v8l-8 4-8-4zM4 8l8 4 8-4M12 12v8'),
  building: line('M6 20V4h12v16M3.5 20h17M9.5 8h.1M14.5 8h.1M9.5 12h.1M14.5 12h.1M10 20v-4h4v4'),
  buoy: line('M9 14l1.5-8h3l1.5 8M12 6V3M4 14h16l-2.5 5h-11z'),
  bus: line('M5 4.5h14v13H5zM5 11.5h14M8 14.5h.1M16 14.5h.1M7.5 17.5v2M16.5 17.5v2'),
  car: line('M3.5 17v-5l2.2-5.5h12.6l2.2 5.5v5zM3.5 12h17M7 14.5h.1M17 14.5h.1M5.5 17v2M18.5 17v2'),
  cloud: line('M7 18a4 4 0 0 1-.5-8A6 6 0 0 1 18 11a3.5 3.5 0 0 1 0 7z'),
  computer: line('M4 5h16v11H4zM2.5 19.5h19'),
  cross: line('M9.5 4h5v5.5H20v5h-5.5V20h-5v-5.5H4v-5h5.5z'),
  dot: '<circle cx="12" cy="12" r="4" fill="currentColor"/>',
  drop: line('M12 3.5c3.5 4.5 6 7.5 6 10.5a6 6 0 0 1-12 0c0-3 2.5-6 6-10.5z'),
  flag: line('M6 21V4h12l-3 4 3 4H6'),
  flame: line('M12 3c1 4 5.5 5.5 5.5 11a5.5 5.5 0 0 1-11 0c0-2.5 1.5-4 2.5-5 .3 1.5 1 2.3 1.8 2.5C11 9 10.5 6 12 3z'),
  helicopter: line('M5 5h14M12 5v3M6 13c0-3 2.5-5 6-5h1c3.5 0 5 2.5 5 5v2H9c-2 0-3-1-3-2zM6 12l-3.5-1.5M8 19h10M10 15v4M15 15v4'),
  house: line('M4 11l8-7 8 7M6 9.5V20h12V9.5M10 20v-6h4v6'),
  mail: line('M3.5 6h17v12h-17zM4 7l8 6 8-6'),
  person: ring(12, 7, 3) + line('M5.5 20c0-4 2.5-7 6.5-7s6.5 3 6.5 7'),
  phone: line('M5 4h4l1.5 4.5L8 10.5a12 12 0 0 0 5.5 5.5l2-2.5L20 15v4a1 1 0 0 1-1 1C11 20 4 13 4 5a1 1 0 0 1 1-1z'),
  pin: ring(12, 10, 2.3) + line('M12 21c-4.5-5-6.5-8-6.5-11a6.5 6.5 0 0 1 13 0c0 3-2 6-6.5 11z'),
  plane: line('M12 3c-1 0-1.5 1-1.5 2.5V9L3 14v2l7.5-2v4L8 20v1l4-1 4 1v-1l-2.5-2v-4l7.5 2v-2l-7.5-5V5.5C13.5 4 13 3 12 3z'),
  sail: line('M4 17h16l-2.5 3.5h-11zM11 14V3L4.5 14zM14 14V7l5 7z'),
  satellite: line('M9.5 12 12 9.5l2.5 2.5L12 14.5zM10.7 10.7 7.5 7.5M13.3 13.3l3.2 3.2M8.8 3.8 3.8 8.8l2.4 2.4 5-5zM17.8 12.8l-5 5 2.4 2.4 5-5zM5 15a5 5 0 0 0 4 4M4.5 19.5h.1'),
  shield: line('M12 3.5l7 2.5v5.5c0 4.5-3 7.5-7 9-4-1.5-7-4.5-7-9V6z'),
  ship: line('M3 14h18l-3 5.5H6zM6.5 14v-4h11v4M12 10V5'),
  tent: line('M12 5 3 19h18zM12 11l-4 8M12 11l4 8'),
  train: line('M6 4.5h12v12H6zM6 10.5h12M9 13.5h.1M15 13.5h.1M8 16.5 6 20M16 16.5l2 3.5'),
  triangle: line('M12 5l8 14H4z'),
  truck: ring(7, 17, 2) + ring(17, 17, 2) + line('M5 17H2.5V6h11v11H9M13.5 10h4l4 4v3H19M15 17h-1.5'),
  wind: line('M3 9h11a2.5 2.5 0 1 0-2.5-2.5M3 13h15a2.5 2.5 0 1 1-2.5 2.5M3 17h7'),
};

export type GlyphName = keyof typeof GLYPHS;

/** El dibujo como texto, para los carteles del mapa. En la página se usa `Icon`. */
export const glyph = (name: GlyphName, size = 16) =>
  `<svg class="glyph" viewBox="0 0 24 24" width="${size}" height="${size}" aria-hidden="true">${GLYPHS[name]}</svg>`;

export const glyphBody = (name: GlyphName) => GLYPHS[name];
