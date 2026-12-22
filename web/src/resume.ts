// Al recargar la página (F5) se sigue escuchando como antes, con el mismo volumen.
import { audioPlayer } from './audio';
import { connection } from './connection';
import { useLink } from './link';
import { useApp } from './store';

const KEY = 'rustysdr.audio';

interface Audio {
  on: boolean;
  volume: number;
  muted: boolean;
}

/** Al salir de la página. */
export function saveAudio() {
  const { audioOn, volume, muted } = useApp.getState();
  // También si quedó sin responder el pedido de seguir escuchando.
  const on = audioOn || useLink.getState().listen === 'again';
  try {
    sessionStorage.setItem(KEY, JSON.stringify({ on, volume, muted } satisfies Audio));
  } catch {
    // Sin lugar para guardar, hay que volver a apretar Escuchar.
  }
}

/** Solo al recargar: a quien vuelve más tarde no tiene que empezar a sonarle de golpe. */
export async function resumeAudio() {
  const [entry] = performance.getEntriesByType('navigation') as PerformanceNavigationTiming[];
  if (entry?.type !== 'reload') return;
  let saved: Audio | null = null;
  try {
    saved = JSON.parse(sessionStorage.getItem(KEY) ?? 'null') as Audio | null;
  } catch {
    return;
  }
  if (!saved || !(saved.volume >= 0 && saved.volume <= 1.5)) return;
  const { volume, muted } = saved;
  useApp.getState().set({ volume, muted });
  audioPlayer.setVolume(muted ? 0 : volume);
  if (!saved.on) return;
  const allowed = await audioPlayer.allowed();
  // Mientras tanto pudo haber apretado Escuchar.
  if (useApp.getState().audioOn) return;
  if (allowed) void connection.setAudio(true);
  else waitForGesture();
}

/** Alcanza con un clic o una tecla en cualquier parte, por ejemplo para sintonizar. */
function waitForGesture() {
  useLink.setState({ listen: 'again' });
  const events = ['click', 'keydown'] as const;
  const go = (ev: Event) => {
    // Los botones del cartel tienen lo suyo, y Escape lo cierra.
    if (ev.target instanceof Element && ev.target.closest('.link-prompt')) return;
    if (ev instanceof KeyboardEvent && ['Escape', 'Control', 'Shift', 'Alt', 'Meta', 'F5'].includes(ev.key)) return;
    if (useLink.getState().listen !== 'again') return stop();
    stop();
    useLink.setState({ listen: null });
    // El clic pudo ser en el botón Escuchar.
    if (!useApp.getState().audioOn) void connection.setAudio(true);
  };
  const stop = () => events.forEach((e) => window.removeEventListener(e, go));
  events.forEach((e) => window.addEventListener(e, go));
}

/** Chrome deja seguir sonando si la recarga la pide la página, pero no si la hace el navegador: mientras se
 *  escucha, F5 y Ctrl+R los atiende la página. */
export function reloadOnKey(ev: KeyboardEvent) {
  const key = ev.key === 'F5' ? !ev.ctrlKey && !ev.metaKey : ev.key.toLowerCase() === 'r' && (ev.ctrlKey || ev.metaKey);
  if (!key || ev.shiftKey || ev.altKey || ev.repeat || !useApp.getState().audioOn) return;
  ev.preventDefault();
  location.reload();
}
