import type { Dict } from './i18n';

// Símbolos APRS más comunes → emoji (tabla primaria `/`; la alternativa `\` y las superposiciones
// usan el dibujo base cuando no hay uno propio). Los nombres están en los textos de cada idioma
// (`aprsSymbols`), con la clave `/x` o `\x`.

const PRIMARY: Record<string, string> = {
  '!': '\ud83d\ude93',
  '#': '\ud83d\udcf6',
  $: '\u260e\ufe0f',
  '%': '\ud83d\udce1',
  '&': '\ud83d\udce1',
  "'": '\ud83d\udee9\ufe0f',
  '-': '\ud83c\udfe0',
  '.': '\u274c',
  '/': '\ud83d\udd34',
  ';': '\u26fa',
  '<': '\ud83c\udfcd\ufe0f',
  '=': '\ud83d\ude86',
  '>': '\ud83d\ude97',
  '?': '\ud83d\udda5\ufe0f',
  '@': '\ud83c\udf00',
  A: '\u26d1\ufe0f',
  C: '\ud83d\udef6',
  E: '\ud83d\udc41\ufe0f',
  F: '\ud83d\ude9c',
  H: '\ud83c\udfe8',
  K: '\ud83c\udfeb',
  O: '\ud83c\udf88',
  P: '\ud83d\ude93',
  R: '\ud83d\ude99',
  S: '\ud83d\ude80',
  U: '\ud83d\ude8c',
  X: '\ud83d\ude81',
  Y: '\u26f5',
  '[': '\ud83d\udeb6',
  '\\': '\ud83d\udcd0',
  ']': '\ud83d\udcee',
  '^': '\u2708\ufe0f',
  _: '\ud83c\udf26\ufe0f',
  a: '\ud83d\ude91',
  b: '\ud83d\udeb2',
  c: '\ud83d\udea8',
  d: '\ud83d\ude92',
  e: '\ud83d\udc0e',
  f: '\ud83d\ude92',
  g: '\ud83e\ude82',
  h: '\ud83c\udfe5',
  j: '\ud83d\ude99',
  k: '\ud83d\udefb',
  l: '\ud83d\udcbb',
  n: '\ud83d\udd3a',
  r: '\ud83d\udce1',
  s: '\ud83d\udea2',
  u: '\ud83d\ude9a',
  v: '\ud83d\ude90',
  w: '\ud83d\udca7',
  y: '\ud83c\udfe0',
};

const ALTERNATE: Record<string, string> = {
  '#': '\ud83d\udcf6',
  '&': '\ud83d\udce1',
  '-': '\ud83c\udfe0',
  '>': '\ud83d\ude97',
  _: '\ud83c\udf26\ufe0f',
  a: '\ud83d\udc8e',
  k: '\ud83d\ude99',
  r: '\ud83d\udce1',
  u: '\ud83d\ude9a',
  '[': '\ud83d\udccd',
  n: '\ud83d\udd3a',
};

/** Emoji y descripción de un símbolo APRS (`/>` = auto). */
export function aprsSymbol(symbol: string | null | undefined, t: Dict): { icon: string; label: string } {
  const station = { icon: '📍', label: t.aprs.station };
  if (!symbol || symbol.length < 2) return station;
  const [table, code] = [symbol[0], symbol[1]];
  const alt = table !== '/' && ALTERNATE[code] !== undefined;
  const icon = alt ? ALTERNATE[code] : PRIMARY[code];
  if (icon === undefined) return station;
  return { icon, label: (alt ? t.aprsSymbols[`\\${code}`] : t.aprsSymbols[`/${code}`]) ?? t.aprs.station };
}
