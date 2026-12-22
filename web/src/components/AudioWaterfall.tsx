import { useEffect, useRef, useState } from 'react';
import { connection } from '../connection';
import { useT } from '../i18n';
import { useApp } from '../store';
import { canvas as colors } from '../theme';
import { isDigital } from '../tuning';
import { Icon } from './Icon';

/** Lo que manda el servidor: 1024 puntos de 0 a 6 kHz, 0 a 255 entre −130 y −10 dBFS. */
const BINS = 1024;
const MAX_HZ = 6000;
const DB_PER_STEP = 120 / 255;
/** Cuántos dB por encima del ruido llega a blanco. */
const SPAN_DB = 35;

/** Qué parte del audio mostrar: la que deja pasar el filtro, con un margen. */
export function audioRange(low: number, high: number): [number, number] {
  let [a, b] = low >= 0 ? [low, high] : high <= 0 ? [-high, -low] : [0, Math.max(-low, high)];
  a = Math.max(0, a - 100);
  b = Math.min(MAX_HZ, b + 100);
  if (b - a < 500) b = Math.min(MAX_HZ, a + 500);
  return [a, b];
}

/** Marcas de la escala cada 250, 500 o 1000 Hz, según el ancho. */
function ticks(a: number, b: number): number[] {
  const step = b - a > 3000 ? 1000 : b - a > 1200 ? 500 : 250;
  const out = [];
  for (let f = Math.ceil(a / step) * step; f <= b; f += step) out.push(f);
  return out;
}

/**
 * La cascada del audio en los modos digitales que lo decodifican (FT8, PSK, RTTY, SSTV...), como
 * la de OpenWebRX: muestra ampliado lo que pasa por el filtro, para ver bien cada señal.
 */
export function AudioWaterfall() {
  const digital = useApp((s) => isDigital(s.mode));
  const [low, high] = audioRange(
    useApp((s) => s.lowCut),
    useApp((s) => s.highCut),
  );
  const [active, setActive] = useState(false);
  const [open, setOpen] = useState(() => localStorage.getItem('rustysdr.audiofall') !== 'off');
  const canvas = useRef<HTMLCanvasElement>(null);
  const t = useT();

  // Se muestra mientras lleguen filas: el servidor las manda solo en esos modos.
  useEffect(() => {
    let last = 0;
    let floor = NaN;
    let range = '';
    const off = connection.onAudioRow((row) => {
      last = performance.now();
      setActive(true);
      const c = canvas.current;
      const ctx = c?.getContext('2d');
      if (!c || !ctx || row.length !== BINS) return;
      const { lowCut, highCut } = useApp.getState();
      const [a, b] = audioRange(lowCut, highCut);
      const w = c.width;
      const h = c.height;
      if (`${a} ${b} ${w}` !== range) {
        range = `${a} ${b} ${w}`;
        ctx.clearRect(0, 0, w, h);
      }
      const first = (a / MAX_HZ) * BINS;
      const per = ((b - a) / MAX_HZ) * (BINS / w);
      // Cada punto de pantalla: lo más fuerte de los puntos de la FFT que le tocan.
      const px = new Float32Array(w);
      for (let x = 0; x < w; x++) {
        const from = Math.floor(first + x * per);
        const to = Math.max(from + 1, Math.floor(first + (x + 1) * per));
        let m = 0;
        for (let i = from; i < to && i < BINS; i++) m = Math.max(m, row[i]);
        px[x] = m;
      }
      // El ruido: lo más tranquilo de la fila, siguiéndolo despacio.
      const sorted = Float32Array.from(px).sort();
      const quiet = sorted[Math.floor(w * 0.2)];
      floor = Number.isNaN(floor) ? quiet : floor + (quiet - floor) * 0.1;
      const base = floor - 3 / DB_PER_STEP;
      const scale = 255 / (SPAN_DB / DB_PER_STEP);
      ctx.drawImage(c, 0, 0, w, h - 1, 0, 1, w, h - 1);
      const line = ctx.createImageData(w, 1);
      for (let x = 0; x < w; x++) {
        const v = Math.max(0, Math.min(255, (px[x] - base) * scale)) | 0;
        line.data.set(colors.palette.subarray(v * 4, v * 4 + 4), x * 4);
      }
      ctx.putImageData(line, 0, 0);
    });
    const id = setInterval(() => {
      if (performance.now() - last > 3000) setActive(false);
    }, 1000);
    return () => {
      off();
      clearInterval(id);
    };
  }, []);

  // El lienzo, del ancho que ocupa en pantalla.
  useEffect(() => {
    const c = canvas.current;
    if (!c) return;
    const fit = () => {
      const w = Math.round(c.clientWidth * Math.min(2, window.devicePixelRatio || 1));
      if (w > 0 && c.width !== w) c.width = w;
    };
    fit();
    const ro = new ResizeObserver(fit);
    ro.observe(c);
    return () => ro.disconnect();
  }, [open, active, digital]);

  if (!digital || !active) return null;
  const toggle = () => {
    localStorage.setItem('rustysdr.audiofall', open ? 'off' : 'on');
    setOpen(!open);
  };
  return (
    <div className={`audio-fall ${open ? '' : 'closed'}`} role="group" aria-label={t.audioFall.label}>
      <button className="audio-fall-head" onClick={toggle} aria-expanded={open} title={open ? t.audioFall.hide : t.audioFall.show}>
        <span>{t.audioFall.label}</span>
        {open && (
          <span className="muted">
            {low}–{high} Hz
          </span>
        )}
        <Icon name={open ? 'expand' : 'next'} size={12} />
      </button>
      {open && (
        <>
          <canvas ref={canvas} height={110} />
          <div className="audio-fall-scale" aria-hidden>
            {ticks(low, high).map((f) => (
              <span key={f} style={{ left: `${((f - low) / (high - low)) * 100}%` }}>
                {f >= 1000 ? `${f / 1000}k` : f}
              </span>
            ))}
          </div>
        </>
      )}
    </div>
  );
}
