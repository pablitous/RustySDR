// Íconos del mapa para barcos (AIS) y aviones (ADS-B y VDL2): siluetas vistas desde arriba, con la
// proa hacia el norte, que después se giran según el rumbo. Lo que no apunta a ningún lado (una
// boya, una torre, un barco quieto del que no se sabe la proa) va de costado y sin girar.
import type { Spot } from '../protocol';

export type IconKind =
  // Barcos
  | 'ship'
  | 'cargo'
  | 'tanker'
  | 'passenger'
  | 'fishing'
  | 'sailing'
  | 'pleasure'
  | 'fast'
  | 'service'
  | 'official'
  | 'rescue'
  // Otros que transmiten AIS
  | 'base'
  | 'aton'
  | 'sart'
  // Aviones
  | 'jet'
  | 'heavy'
  | 'light'
  | 'fighter'
  | 'helicopter'
  | 'glider'
  | 'balloon'
  | 'drone'
  | 'vehicle'
  | 'obstacle'
  // LoRa
  | 'node'
  | 'repeater'
  | 'paraglider';

interface Shape {
  color: string;
  /** Tamaño en pantalla (px). */
  size: number;
  /** Dibujo en un cuadro de −16 a 16; `currentColor` es el color. */
  svg: string;
  /** Si gira según el rumbo. */
  turns: boolean;
  /** Barcos: el dibujo de costado, para cuando no se sabe hacia dónde apunta. */
  side?: string;
}

const EDGE = 'stroke="#0b0f14" stroke-width="1.4" stroke-linejoin="round" stroke-linecap="round"';
const DECK = 'fill="#fff" fill-opacity="0.9"';
const DARK = 'fill="#0b0f14" fill-opacity="0.55"';

/** Casco visto desde arriba: medio ancho y medio largo. */
const hull = (w: number, l: number) =>
  `<path d="M0,${-l} C${w * 0.75},${-l * 0.72} ${w},${-l * 0.5} ${w},${-l * 0.25} L${w},${l * 0.82} Q${w},${l} ${w * 0.6},${l} L${-w * 0.6},${l} Q${-w},${l} ${-w},${l * 0.82} L${-w},${-l * 0.25} C${-w},${-l * 0.5} ${-w * 0.75},${-l * 0.72} 0,${-l} Z" fill="currentColor" ${EDGE}/>`;

const box = (x: number, y: number, w: number, h: number, fill = DECK) =>
  `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="0.7" ${fill}/>`;

/** Barco de costado; `top` es lo que lleva sobre la cubierta. */
const side = (top: string) =>
  `${top}<path d="M-14,3 L14,3 L10,11 Q9.5,12 8,12 L-9,12 Q-10.5,12 -11,11 Z" fill="currentColor" ${EDGE}/>`;
const CABIN = `<path d="M-7,3 L-7,-3 L-3,-3 L-3,-9 L1,-9 L1,-3 L6,-3 L6,3 Z" fill="#fff" ${EDGE}/>`;
const SAILS = `<path d="M-1,1 L-1,-14 L-10,1 Z M1.5,1 L1.5,-11 L9,1 Z" fill="#fff" ${EDGE}/>`;

/** `size` es el largo aproximado del casco (px). */
const ship = (color: string, size: number, svg: string, top = CABIN): Shape => ({
  color,
  size: size + 5,
  svg,
  turns: true,
  side: side(top),
});

/** Avión visto desde arriba: mitad derecha del contorno; la izquierda es su espejo. */
const plane = (right: [number, number][], extra = '') => {
  const left = right.map(([x, y]) => [-x, y]).reverse();
  return `${extra}<path d="M${[...right, ...left].map((p) => p.join(',')).join(' L')} Z" fill="currentColor" ${EDGE}/>`;
};
const engines = (at: [number, number][]) =>
  at
    .flatMap(([x, y]) => [x, -x].map((e) => `<rect x="${e - 1.1}" y="${y}" width="2.2" height="4.5" rx="1" fill="currentColor" ${EDGE}/>`))
    .join('');

const SHAPES: Record<IconKind, Shape> = {
  ship: ship('#f59e0b', 28, hull(5, 14) + box(-3, 5, 6, 5)),
  cargo: ship(
    '#22c55e',
    32,
    hull(5, 15) + [-7, -2.5, 2].map((y) => box(-3.2, y, 6.4, 3.4, DARK)).join('') + box(-3.6, 8.5, 7.2, 3.5),
    `<path d="M-10,3 V-3 H-5 V-7 H4 V3 Z" fill="#fff" ${EDGE}/><path d="M6,3 V-9 H10 V3 Z" fill="#fff" ${EDGE}/>`,
  ),
  tanker: ship(
    '#ef4444',
    32,
    hull(5, 15) + `<path d="M0,-9 V7" stroke="#fff" stroke-width="1.4"/><circle cy="-5" r="2.3" ${DARK}/><circle cy="1.5" r="2.3" ${DARK}/>` + box(-3.6, 8.5, 7.2, 3.5),
    `<path d="M-10,0 H4 M-6,3 V0 M0,3 V0" fill="none" ${EDGE}/><path d="M5,3 V-8 H10 V3 Z" fill="#fff" ${EDGE}/>`,
  ),
  passenger: ship(
    '#3b82f6',
    32,
    hull(5.2, 15) + box(-3.4, -6, 6.8, 17) + `<circle cy="0" r="1.5" ${DARK}/><circle cy="5" r="1.5" ${DARK}/>`,
    `<path d="M-11,3 V-1 H-8 V-5 H-3 V-10 H1 V-5 H8 V-1 H10 V3 Z" fill="#fff" ${EDGE}/>`,
  ),
  fishing: ship(
    '#fb7185',
    26,
    `<path d="M-4,2 L-12,8 M4,2 L12,8" ${EDGE}/>` + hull(4.8, 12) + box(-2.8, -4, 5.6, 5),
    `<path d="M4,3 V-12 L-10,-2" fill="none" ${EDGE}/><path d="M0,3 V-4 H7 V3 Z" fill="#fff" ${EDGE}/>`,
  ),
  sailing: ship('#c084fc', 26, hull(4.4, 13) + `<path d="M0,-7 Q5.5,0 0.5,8 Z" fill="#fff" ${EDGE}/>`, SAILS),
  pleasure: ship('#e879f9', 24, hull(4.8, 12) + `<path d="M-2.8,-2 Q0,-5.5 2.8,-2 L2.8,5 H-2.8 Z" ${DECK}/>`),
  fast: ship(
    '#facc15',
    28,
    `<path d="M0,-15 L5,2 L5,13 L1.5,13 L0,9 L-1.5,13 L-5,13 L-5,2 Z" fill="currentColor" ${EDGE}/>` + box(-2.4, 0, 4.8, 5),
  ),
  service: ship('#22d3ee', 24, hull(6, 11) + box(-3, -4, 6, 5) + `<circle cy="5.5" r="1.8" ${DARK}/>`),
  official: ship('#94a3b8', 30, hull(4.4, 15) + box(-2.2, -3, 4.4, 7) + `<circle cy="-7" r="1.8" ${DARK}/>`),
  rescue: ship('#f97316', 28, hull(5.2, 13) + `<path d="M-1.3,-4 h2.6 v3 h3 v2.6 h-3 v3 h-2.6 v-3 h-3 v-2.6 h3 Z" fill="#fff"/>`),
  base: {
    color: '#38bdf8',
    size: 26,
    turns: false,
    svg:
      `<path d="M0,-6 L-7,14 M0,-6 L7,14 M-3,3 H3 M-5,9 H5" fill="none" stroke="#0b0f14" stroke-width="4.5" stroke-linecap="round"/>` +
      `<path d="M0,-6 L-7,14 M0,-6 L7,14 M-3,3 H3 M-5,9 H5 M-6,-13 Q-10,-7 -6,-1 M6,-13 Q10,-7 6,-1" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/>` +
      `<circle cy="-7" r="3" fill="currentColor" ${EDGE}/>`,
  },
  aton: {
    color: '#a3e635',
    size: 24,
    turns: false,
    svg:
      `<path d="M-4,4 L-2,-8 H2 L4,4 Z" fill="currentColor" ${EDGE}/><circle cy="-11" r="3" fill="#fff" ${EDGE}/>` +
      `<path d="M-10,4 H10 L7,11 H-7 Z" fill="currentColor" ${EDGE}/>`,
  },
  sart: {
    color: '#dc2626',
    size: 30,
    turns: false,
    svg:
      `<circle r="10" fill="none" stroke="#0b0f14" stroke-width="8"/><circle r="10" fill="none" stroke="currentColor" stroke-width="5.5"/>` +
      `<circle r="10" fill="none" stroke="#fff" stroke-width="5.5" stroke-dasharray="7.854" stroke-dashoffset="3.927"/>`,
  },
  jet: {
    color: '#60a5fa',
    size: 32,
    turns: true,
    svg: plane(
      [[0, -15], [1.8, -11.5], [1.8, -4.5], [14, 4], [14, 6.5], [1.8, 2.5], [1.4, 9.5], [5.5, 12.8], [5.5, 14.5], [0, 13]],
      engines([[5.6, -3.2]]),
    ),
  },
  heavy: {
    color: '#60a5fa',
    size: 40,
    turns: true,
    svg: plane(
      [[0, -15.5], [2.2, -12], [2.2, -5], [15, 4.5], [15, 6.8], [2.2, 3], [1.7, 10], [6, 13.2], [6, 15], [0, 13.6]],
      engines([[5.5, -3.6], [10, -0.2]]),
    ),
  },
  light: {
    color: '#60a5fa',
    size: 26,
    turns: true,
    svg: `<path d="M-4.5,-12 H4.5" ${EDGE}/>` + plane([[0, -12], [2, -10], [2.2, -5.5], [14, -5], [14, -0.5], [2, 0.5], [1, 9], [5.5, 9.5], [5.5, 12.5], [0, 13]]),
  },
  fighter: {
    color: '#60a5fa',
    size: 28,
    turns: true,
    svg: plane([[0, -15], [1.8, -8], [2.6, -3], [11, 7], [11, 9.5], [3, 8.5], [6, 13], [6, 14.5], [0, 13]]),
  },
  helicopter: {
    color: '#60a5fa',
    size: 32,
    turns: true,
    svg:
      `<path d="M-1,3 H1 L0.8,13 H3.5 V15 H-3.5 V13 H-0.8 Z" fill="currentColor" ${EDGE}/>` +
      `<ellipse cy="-2" rx="5.2" ry="8" fill="currentColor" ${EDGE}/>` +
      `<path d="M-10,-12 L10,8 M10,-12 L-10,8" stroke="#0b0f14" stroke-width="2.4" stroke-linecap="round"/>` +
      `<path d="M-10,-12 L10,8 M10,-12 L-10,8" stroke="#fff" stroke-width="1" stroke-linecap="round"/>`,
  },
  glider: {
    color: '#60a5fa',
    size: 30,
    turns: true,
    svg: plane([[0, -10], [1.4, -6], [1.4, -3.5], [15.3, -2], [15.3, -0.3], [1.2, 0.5], [0.8, 9], [4.5, 9.8], [4.5, 11.8], [0, 12]]),
  },
  balloon: {
    color: '#60a5fa',
    size: 28,
    turns: false,
    svg:
      `<path d="M-5,4 L-2,10 M5,4 L2,10" ${EDGE}/><path d="M0,-15 C12,-15 11,-2 4.5,5 H-4.5 C-11,-2 -12,-15 0,-15 Z" fill="currentColor" ${EDGE}/>` +
      `<path d="M0,-15 C5,-10 4,0 2,5 H-2 C-4,0 -5,-10 0,-15 Z" fill="#fff" fill-opacity="0.75"/><rect x="-3" y="9.5" width="6" height="5" rx="1" fill="currentColor" ${EDGE}/>`,
  },
  drone: {
    color: '#60a5fa',
    size: 26,
    turns: false,
    svg:
      `<path d="M-9,-9 L9,9 M9,-9 L-9,9" stroke="#0b0f14" stroke-width="4"/><path d="M-9,-9 L9,9 M9,-9 L-9,9" stroke="currentColor" stroke-width="2"/>` +
      [[-9, -9], [9, -9], [-9, 9], [9, 9]].map(([x, y]) => `<circle cx="${x}" cy="${y}" r="4.5" fill="#fff" ${EDGE}/>`).join('') +
      `<rect x="-4" y="-4" width="8" height="8" rx="2" fill="currentColor" ${EDGE}/>`,
  },
  vehicle: {
    color: '#facc15',
    size: 22,
    turns: true,
    svg: `<rect x="-6" y="-12" width="12" height="24" rx="3.5" fill="currentColor" ${EDGE}/><rect x="-4" y="-6" width="8" height="4" rx="1" ${DARK}/><rect x="-4" y="6" width="8" height="3" rx="1" ${DARK}/>`,
  },
  obstacle: {
    color: '#f87171',
    size: 24,
    turns: false,
    svg: `<path d="M0,-13 L13,11 H-13 Z" fill="currentColor" ${EDGE}/><path d="M0,-5 V3" stroke="#fff" stroke-width="2.6" stroke-linecap="round"/><circle cy="7" r="1.6" fill="#fff"/>`,
  },
  node: {
    color: '#c084fc',
    size: 24,
    turns: false,
    svg:
      `<path d="M4,-4 V-14" stroke="#0b0f14" stroke-width="4.6" stroke-linecap="round"/><path d="M4,-4 V-14" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"/>` +
      `<rect x="-7" y="-5" width="14" height="18" rx="2.5" fill="currentColor" ${EDGE}/><rect x="-4" y="-2" width="8" height="6" rx="1" ${DECK}/>`,
  },
  repeater: {
    color: '#c084fc',
    size: 28,
    turns: false,
    svg:
      `<path d="M0,-6 L-7,14 M0,-6 L7,14 M-3,3 H3 M-5,9 H5 M-6,-13 Q-10,-7 -6,-1 M6,-13 Q10,-7 6,-1" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/>` +
      `<circle cy="-7" r="3" fill="currentColor" ${EDGE}/>`,
  },
  paraglider: {
    color: '#c084fc',
    size: 30,
    turns: false,
    svg:
      `<path d="M-12,-3 L0,10 L12,-3 M-5,-7 L0,10 L5,-7" fill="none" stroke="currentColor" stroke-width="1.2"/>` +
      `<path d="M-14,-2 C-10,-16 10,-16 14,-2 C8,-9 -8,-9 -14,-2 Z" fill="currentColor" ${EDGE}/><circle cy="11" r="3" fill="#fff" ${EDGE}/>`,
  },
};

/** Clase de barco, según el código de tipo de AIS. */
function shipKind(code: number | null | undefined): IconKind {
  if (code == null) return 'ship';
  if (code === 30) return 'fishing';
  if (code === 36) return 'sailing';
  if (code === 37) return 'pleasure';
  if (code === 35 || code === 55) return 'official';
  if (code === 51 || code === 58) return 'rescue';
  if ((code >= 31 && code <= 34) || (code >= 50 && code <= 54)) return 'service';
  switch (Math.floor(code / 10)) {
    case 2:
    case 4:
      return 'fast';
    case 6:
      return 'passenger';
    case 7:
      return 'cargo';
    case 8:
      return 'tanker';
    default:
      return 'ship';
  }
}

/** Clase de avión, según su categoría de ADS-B. Sin categoría, un avión de línea. */
const PLANES: Record<string, IconKind> = {
  A1: 'light',
  A4: 'heavy',
  A5: 'heavy',
  A6: 'fighter',
  A7: 'helicopter',
  B1: 'glider',
  B2: 'balloon',
  B4: 'light',
  B6: 'drone',
  C1: 'vehicle',
  C2: 'vehicle',
  C3: 'obstacle',
  C4: 'obstacle',
  C5: 'obstacle',
};

/** Lo que usa LoRa: casi todo son nodos fijos; con FANET, lo que vuela. */
const LORA: Record<string, IconKind> = {
  repeater: 'repeater',
  room: 'repeater',
  station: 'repeater',
  paraglider: 'paraglider',
  hangglider: 'paraglider',
  balloon: 'balloon',
  glider: 'glider',
  plane: 'light',
  helicopter: 'helicopter',
  drone: 'drone',
  vehicle: 'vehicle',
};

export function iconKind(s: Spot): IconKind {
  if (s.mode === 'lora') return LORA[s.lora?.role ?? ''] ?? 'node';
  if (s.mode === 'dsc' || s.mode === 'dscvhf') return shipKind(undefined);
  if (s.mode === 'sonde') return 'balloon';
  if (s.mode !== 'ais') return PLANES[s.adsb?.category ?? ''] ?? 'jet';
  switch (s.ais?.kind) {
    case 'base':
    case 'aton':
    case 'sart':
      return s.ais.kind;
    case 'sar_aircraft':
      return 'helicopter';
    default:
      return shipKind(s.ais?.ship_type);
  }
}

/** Códigos del transpondedor que avisan de una emergencia. */
const ALERTS = ['7500', '7600', '7700'];

function color(s: Spot, kind: IconKind): string {
  if (s.ais?.kind === 'sar_aircraft') return SHAPES.rescue.color;
  if (s.adsb?.squawk && ALERTS.includes(s.adsb.squawk)) return '#ef4444';
  if (s.adsb?.on_ground && SHAPES[kind].color === SHAPES.jet.color) return '#94a3b8';
  if (s.mode === 'sonde') return '#f472b6';
  if (s.mode === 'lora') return s.lora?.role === 'distress' ? '#ef4444' : SHAPES.node.color;
  if (s.mode === 'vdl2' || s.mode === 'hfdl') return '#22d3ee';
  return SHAPES[kind].color;
}

/** Hacia dónde apunta (grados), o `null` si no se sabe. Quieto, el rumbo del GPS no dice nada. */
function direction(s: Spot): number | null {
  if (s.mode !== 'ais') return s.course ?? null;
  const moving = (s.speed_kmh ?? 0) >= 1;
  return s.ais?.heading ?? (moving ? (s.course ?? null) : null);
}

const draw = (svg: string, color: string, size: number, turn = 0) =>
  `<svg viewBox="-16 -16 32 32" width="${size}" height="${size}" style="color:${color};transform:rotate(${Number(turn)}deg)" aria-hidden="true">${svg}</svg>`;

/** El ícono de un barco o un avión, girado según su rumbo. Con `size`, para una lista: derecho. */
export function spotIcon(s: Spot, size?: number): string {
  const kind = iconKind(s);
  const shape = SHAPES[kind];
  if (size) return draw(shape.side ?? shape.svg, color(s, kind), size);
  const turn = shape.turns ? direction(s) : 0;
  if (turn === null && shape.side) return draw(shape.side, color(s, kind), 28);
  return draw(shape.svg, color(s, kind), shape.size, turn ?? 0);
}

/** El dibujo de una clase, para la referencia. */
export const kindIcon = (kind: IconKind, size: number) => draw(SHAPES[kind].svg, SHAPES[kind].color, size);

/** Todas las clases, en el orden de la referencia. */
export const ICON_KINDS = Object.keys(SHAPES) as IconKind[];
