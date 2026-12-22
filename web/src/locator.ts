/** Cuadro Maidenhead de 6 caracteres (`GF05te`) de una posición. */
export function toLocator(lat: number, lon: number): string {
  const x = Math.max(0, Math.min(359.9999, lon + 180));
  const y = Math.max(0, Math.min(179.9999, lat + 90));
  const letter = (v: number, from: string) => String.fromCharCode(from.charCodeAt(0) + Math.floor(v));
  return (
    letter(x / 20, 'A') +
    letter(y / 10, 'A') +
    Math.floor((x % 20) / 2) +
    Math.floor(y % 10) +
    letter((x % 2) * 12, 'a') +
    letter((y % 1) * 24, 'a')
  );
}
