// Búsqueda en la lista de perfiles, por texto y por la parte del espectro que cubre cada uno.

/** Rango de frecuencias, en Hz. */
type Span = [from: number, to: number];

interface Term {
  /** Se busca en el nombre, el receptor y el modo. */
  text: string | null;
  /** Alcanza con que el perfil cubra algo de alguno. */
  spans: Span[];
}

/** Sin mayúsculas ni acentos, para que «avion» encuentre «Aviones» y «policia», «Policía». */
export const plain = (s: string) =>
  s
    .normalize('NFD')
    .replace(/\p{Diacritic}/gu, '')
    .toLowerCase();

const NUMBER = '\\d+(?:[.,]\\d*)?';
const RANGE = new RegExp(`(${NUMBER})(?:\\s*[-–]\\s*|\\s+(?:a|to)\\s+)(${NUMBER})\\s*(mhz|khz)?(?!\\S)`, 'g');
// Con el espacio de adelante capturado: Safari no entiende `(?<!` hasta la 16.4 y dejaba la página en negro.
const SINGLE = new RegExp(`(^|\\s)(${NUMBER})(?:\\s*(mhz|khz))?(?!\\S)`, 'g');

/** Las frecuencias que empiezan como lo escrito: «14.2» va de 14,2 a 14,3 MHz. */
function typed(number: string, unit?: string): Span[] {
  const [whole, decimals] = number.split(/[.,]/);
  const value = Number(`${whole}.${decimals || 0}`);
  const size = 10 ** -(decimals?.length ?? 0);
  const span = (scale: number): Span => [value * scale, (value + size) * scale];
  if (unit) return [span(unit === 'khz' ? 1e3 : 1e6)];
  if (decimals !== undefined) return [span(1e6)];
  // Puede faltar escribir: «14» también es el principio de 144 y de 1420.
  const spans = [0, 1, 2, 3].filter((k) => whole.length + k <= 4).map((k) => span(1e6 * 10 ** k));
  // Con cuatro cifras o más puede estar en kHz.
  return whole.length >= 4 ? [...spans, span(1e3)] : spans;
}

export function parseSearch(search: string): Term[] {
  const terms: Term[] = [];
  const rest = plain(search)
    .replace(RANGE, (_, a: string, b: string, unit?: string) => {
      const scale = unit === 'khz' ? 1e3 : 1e6;
      const [from, to] = [a, b].map((n) => Number(n.replace(',', '.')) * scale).sort((x, y) => x - y);
      terms.push({ text: null, spans: [[from, to]] });
      return ' ';
    })
    .replace(SINGLE, (_, _before: string, n: string, unit?: string) => {
      terms.push({ text: unit ? null : n, spans: typed(n, unit) });
      return ' ';
    });
  for (const text of rest.split(/\s+/)) if (text) terms.push({ text, spans: [] });
  return terms;
}

/** Alcanzó con el nombre, sin mirar las frecuencias. */
export const BY_NAME = -1;

/**
 * Si el perfil cumple con todo lo escrito: `BY_NAME`, o a cuántos Hz de su centro queda lo buscado.
 * `null` si no cumple. De menor a mayor, van primero los mejores.
 */
export function matchProfile(
  terms: Term[],
  text: string,
  { center_hz, sample_rate }: { center_hz: number; sample_rate: number },
): number | null {
  const [low, high] = [center_hz - sample_rate / 2, center_hz + sample_rate / 2];
  let far = BY_NAME;
  for (const t of terms) {
    if (t.text !== null && text.includes(t.text)) continue;
    const covered = t.spans.filter(([from, to]) => from < high && to > low);
    if (!covered.length) return null;
    far = Math.max(far, Math.min(...covered.map(([from, to]) => Math.max(0, from - center_hz, center_hz - to))));
  }
  return far;
}
