/** 145000000 → "145.000 000" (MHz con separación de miles, como en las radios). */
export function formatMHz(hz: number): string {
  const mhz = Math.floor(hz / 1e6);
  const rest = Math.round(hz - mhz * 1e6).toString().padStart(6, '0');
  return `${mhz}.${rest.slice(0, 3)} ${rest.slice(3)}`;
}

export function formatShort(hz: number): string {
  if (hz >= 1e9) return `${+(hz / 1e9).toFixed(3)} GHz`;
  if (hz >= 1e6) return `${+(hz / 1e6).toFixed(3)} MHz`;
  if (hz >= 1e3) return `${+(hz / 1e3).toFixed(2)} kHz`;
  return `${hz} Hz`;
}
