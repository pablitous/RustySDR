import { useEffect, useRef } from 'react';
import { tuneSteps } from '../steps';
import { useT } from '../i18n';
import { Icon } from './Icon';

/** Botones para mover la frecuencia de a un paso en pantallas táctiles, que no tienen rueda ni
 *  flechas. Mantenerlos apretados repite. */
export function TuneButtons() {
  const t = useT();
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const stop = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
  };
  useEffect(() => stop, []);
  const button = (dir: 1 | -1) => (
    <button
      className="chip"
      aria-label={dir < 0 ? t.controls.stepDown : t.controls.stepUp}
      onPointerDown={(ev) => {
        if (ev.button !== 0) return;
        ev.currentTarget.setPointerCapture(ev.pointerId);
        stop();
        tuneSteps(dir);
        const repeat = () => {
          tuneSteps(dir);
          timer.current = setTimeout(repeat, 120);
        };
        timer.current = setTimeout(repeat, 450);
      }}
      onPointerUp={stop}
      onPointerCancel={stop}
      onLostPointerCapture={stop}
      // Con el teclado no hay puntero: ahí llega solo el clic.
      onClick={(ev) => ev.detail === 0 && tuneSteps(dir)}
      onContextMenu={(ev) => ev.preventDefault()}
    >
      <Icon name={dir < 0 ? 'previous' : 'next'} />
    </button>
  );
  return (
    <div className="group tune-buttons">
      {button(-1)}
      {button(1)}
    </div>
  );
}
