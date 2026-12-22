import { useEffect, useRef, useState } from 'react';
import { connection } from './connection';
import { useScan } from './scanner';
import { useApp } from './store';

/** Con el ahorro de datos, le dice al servidor qué parte de la cascada se ve y en cuántos puntos.
 *  `start` y `span` en fracciones de la banda. */
export function useDataSaver(width: number, start: number, span: number) {
  // El escáner mira toda la banda: mientras anda hace falta la cascada completa.
  const scanning = useScan((s) => s.on);
  const on = useApp((s) => s.dataSaver || s.lightWaterfall) && !scanning;
  const open = useApp((s) => s.status === 'open');
  const [hidden, setHidden] = useState(document.hidden);
  /** Si el servidor está mandando la cascada reducida (en cada conexión empieza completa). */
  const reduced = useRef(false);

  useEffect(() => {
    const update = () => setHidden(document.hidden);
    document.addEventListener('visibilitychange', update);
    return () => document.removeEventListener('visibilitychange', update);
  }, []);

  useEffect(() => {
    if (!open) {
      reduced.current = false;
      return;
    }
    if (!on) {
      if (reduced.current) connection.send({ type: 'waterfall', width: null });
      reduced.current = false;
      return;
    }
    if (!width) return;
    const send = () => {
      // Más de dos puntos por píxel no se distinguen en una cascada.
      const dots = Math.round(width * Math.min(2, window.devicePixelRatio || 1));
      connection.send({ type: 'waterfall', width: hidden ? 0 : dots, lo: start, span });
      reduced.current = true;
    };
    // Mientras dura un gesto se espera a que termine.
    const id = setTimeout(send, reduced.current && !hidden ? 150 : 0);
    return () => clearTimeout(id);
  }, [on, open, hidden, width, start, span]);
}
