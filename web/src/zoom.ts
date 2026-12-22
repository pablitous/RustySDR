import type { ReceiverState } from './protocol';
import { useApp } from './store';
import { maxZoom, viewRange } from './tuning';

// --- Al recargar la página se vuelve a la misma vista ---

const KEY = 'rustysdr.view';

/** La vista vale para el receptor, el perfil y la resolución donde se eligió. */
export const viewKey = (rx: ReceiverState | null) => (rx ? `${rx.receiver}/${rx.profile}/${rx.fft_size}` : '');

interface View {
  key: string;
  zoom: number;
  center: number;
}

/** La de antes de recargar, hasta que se usa. */
let saved: View | null = null;
try {
  // De esta pestaña, no de todo el navegador.
  saved = JSON.parse(sessionStorage.getItem(KEY) ?? 'null') as View | null;
} catch {
  // Sin poder leerla, se empieza viendo toda la banda.
}
let restoredAt = -Infinity;

/** Al salir de la página. */
export function saveView() {
  const { rx, zoom, viewCenter } = useApp.getState();
  if (!rx) return;
  try {
    sessionStorage.setItem(KEY, JSON.stringify({ key: viewKey(rx), zoom, center: viewCenter } satisfies View));
  } catch {
    // Sin lugar para guardar, la próxima vez se ve toda la banda.
  }
}

/** Al llegar un perfil: toda la banda o, si se acaba de recargar la página, lo que se estaba viendo. */
export function startView() {
  const { rx, set } = useApp.getState();
  if (rx && saved?.key === viewKey(rx) && saved.zoom > 1) {
    const zoom = Math.min(maxZoom(rx.fft_size), saved.zoom);
    set({ zoom, viewCenter: viewRange(rx.sample_rate, zoom, saved.center || 0).center });
    restoredAt = performance.now();
  } else set({ zoom: 1, viewCenter: 0 });
  if (rx) saved = null;
}

/** Si la vista se acaba de recuperar: mientras llega la sintonía de antes, no tiene que seguirla. */
export const justRestored = () => performance.now() - restoredAt < 2000;

/** Zoom manteniendo fijo el punto bajo el cursor (`frac` = posición 0..1 en pantalla). */
export function zoomAt(factor: number, frac: number) {
  const s = useApp.getState();
  if (!s.rx) return;
  const v = viewRange(s.rx.sample_rate, s.zoom, s.viewCenter);
  zoomTo(s.zoom * factor, v.lo + frac * v.span, frac);
}

/** Zoom que deja la frecuencia `anchor` (Hz respecto del centro) en la posición `frac` de la pantalla. */
export function zoomTo(zoom: number, anchor: number, frac: number) {
  const s = useApp.getState();
  if (!s.rx) return;
  const next = Math.max(1, Math.min(maxZoom(s.rx.fft_size), zoom));
  const span = s.rx.sample_rate / next;
  const center = anchor - (frac - 0.5) * span;
  s.set({ zoom: next, viewCenter: viewRange(s.rx.sample_rate, next, center).center });
}

/** Zoom centrado en la frecuencia sintonizada (botones + y −). */
export function zoomAround(factor: number) {
  const s = useApp.getState();
  if (!s.rx) return;
  const next = Math.max(1, Math.min(maxZoom(s.rx.fft_size), s.zoom * factor));
  s.set({ zoom: next, viewCenter: viewRange(s.rx.sample_rate, next, s.tunedOffset).center });
}
