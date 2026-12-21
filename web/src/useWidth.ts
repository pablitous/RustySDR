import { useEffect, useState, type RefObject } from 'react';

/** Ancho en pantalla (px) de un elemento, actualizado al cambiar de tamaño. */
export function useWidth(ref: RefObject<HTMLElement | null>): number {
  const [width, setWidth] = useState(0);
  useEffect(() => {
    const ro = new ResizeObserver(([e]) => setWidth(e.contentRect.width));
    ro.observe(ref.current!);
    return () => ro.disconnect();
  }, [ref]);
  return width;
}
