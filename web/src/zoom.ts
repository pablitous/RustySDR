import { useApp } from './store';
import { maxZoom, viewRange } from './tuning';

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
