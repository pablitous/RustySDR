// Le avisa al servidor que hay alguien usando la página, para que no cierre la visita por inactividad.
import { connection } from './connection';
import { useApp } from './store';

/** Mientras se usa, cada cuánto se avisa (ms). Bastante menos que el límite más corto, de un minuto. */
const EVERY = 10_000;

export function watchActivity(): () => void {
  let last = -Infinity;
  let at = '';
  const onEvent = (ev: Event) => {
    if (ev instanceof PointerEvent && ev.type === 'pointermove') {
      // El navegador también lo manda con el mouse quieto, si cambia lo que hay debajo.
      const now = `${ev.screenX},${ev.screenY}`;
      const still = at === now || at === '';
      at = now;
      if (still) return;
    }
    const { status, idleEnds, set } = useApp.getState();
    if (status !== 'open') return;
    if (idleEnds === null) {
      if (performance.now() - last < EVERY) return;
    } else if (ev.type.startsWith('pointer')) {
      // Con el aviso a la vista se espera el clic completo: si el aviso se fuera al mover el mouse
      // o al apoyar el dedo, el clic caería en lo que está debajo y cambiaría la frecuencia.
      return;
    }
    last = performance.now();
    connection.send({ type: 'active' });
    if (idleEnds !== null) set({ idleEnds: null });
  };
  const events = ['pointerdown', 'pointermove', 'click', 'keydown', 'wheel', 'touchmove'];
  const options = { capture: true, passive: true };
  events.forEach((e) => window.addEventListener(e, onEvent, options));
  return () => events.forEach((e) => window.removeEventListener(e, onEvent, options));
}
