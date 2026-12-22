import type { GlyphName } from './glyphs';
import type { Dict } from './i18n';

// Símbolos APRS más comunes → ícono (tabla primaria `/`; la alternativa `\` y las superposiciones
// usan el dibujo base cuando no hay uno propio). Los nombres están en los textos de cada idioma
// (`aprsSymbols`), con la clave `/x` o `\x`.

const PRIMARY: Record<string, GlyphName> = {
  '!': 'shield',
  '#': 'antenna',
  $: 'phone',
  '%': 'antenna',
  '&': 'antenna',
  "'": 'plane',
  '-': 'house',
  '.': 'close',
  '/': 'dot',
  ';': 'tent',
  '<': 'bike',
  '=': 'train',
  '>': 'car',
  '?': 'computer',
  '@': 'wind',
  A: 'cross',
  C: 'ship',
  E: 'flag',
  F: 'truck',
  H: 'building',
  K: 'building',
  O: 'balloon',
  P: 'shield',
  R: 'bus',
  S: 'plane',
  U: 'bus',
  X: 'helicopter',
  Y: 'sail',
  '[': 'person',
  '\\': 'triangle',
  ']': 'mail',
  '^': 'plane',
  _: 'cloud',
  a: 'cross',
  b: 'bike',
  c: 'flag',
  d: 'flame',
  e: 'pin',
  f: 'flame',
  g: 'plane',
  h: 'cross',
  j: 'car',
  k: 'truck',
  l: 'computer',
  n: 'triangle',
  r: 'antenna',
  s: 'ship',
  u: 'truck',
  v: 'truck',
  w: 'drop',
  y: 'house',
};

const ALTERNATE: Record<string, GlyphName> = {
  '#': 'antenna',
  '&': 'antenna',
  '-': 'house',
  '>': 'car',
  _: 'cloud',
  a: 'triangle',
  k: 'car',
  r: 'antenna',
  u: 'truck',
  '[': 'pin',
  n: 'triangle',
};

/** Ícono y descripción de un símbolo APRS (`/>` = auto). */
export function aprsSymbol(symbol: string | null | undefined, t: Dict): { icon: GlyphName; label: string } {
  const station = { icon: 'pin' as const, label: t.aprs.station };
  if (!symbol || symbol.length < 2) return station;
  const [table, code] = [symbol[0], symbol[1]];
  const alt = table !== '/' && ALTERNATE[code] !== undefined;
  const icon = alt ? ALTERNATE[code] : PRIMARY[code];
  if (icon === undefined) return station;
  return { icon, label: (alt ? t.aprsSymbols[`\\${code}`] : t.aprsSymbols[`/${code}`]) ?? t.aprs.station };
}
