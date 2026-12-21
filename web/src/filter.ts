// Acciones sobre el filtro que comparten la escala, el espectro y la cascada.

import { connection } from './connection';
import { useApp } from './store';
import { canShiftFilter, moveEdge, shiftFilter } from './tuning';

/** Parte del filtro que se arrastra: un borde o el filtro entero. */
export type Grip = 'low' | 'high' | 'shift';

/** Corre el filtro un paso con la rueda. Devuelve `false` si el modo no lo admite. */
export function nudgeFilter(direction: 1 | -1): boolean {
  const { mode, lowCut, highCut } = useApp.getState();
  if (!canShiftFilter(mode)) return false;
  const step = mode === 'cw' ? 50 : mode === 'nfm' ? 500 : 100;
  connection.setFilter(...shiftFilter(mode, lowCut, highCut, direction * step));
  return true;
}

/** Vuelve al filtro que trae el modo. */
export function resetFilter() {
  const { mode, modes } = useApp.getState();
  const base = modes.find((m) => m.name === mode);
  if (base) connection.setFilter(base.low_cut, base.high_cut);
}

/** Aplica un arrastre de `hz` a partir de los cortes que había al empezar. */
export function dragFilter(grip: Grip, low: number, high: number, hz: number) {
  const { mode } = useApp.getState();
  const d = Math.round(hz / 10) * 10;
  connection.setFilter(
    ...(grip === 'shift'
      ? shiftFilter(mode, low, high, d)
      : moveEdge(mode, low, high, grip, (grip === 'low' ? low : high) + d)),
  );
}
