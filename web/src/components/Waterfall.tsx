import { useEffect, useRef } from 'react';
import { connection } from '../connection';
import { currentStep, useApp } from '../store';
import { WaterfallGl } from '../waterfallGl';
import { canvas as colors, useTheme } from '../theme';
import { canShiftFilter, maxZoom, snapOffset, viewRange } from '../tuning';
import { dragFilter, nudgeFilter, resetFilter, type Grip } from '../filter';
import { useWidth } from '../useWidth';
import { tuneSteps } from '../steps';
import { zoomAround, zoomAt, zoomTo, justRestored, startView, viewKey } from '../zoom';
import { useT } from '../i18n';
import { useDataSaver } from '../useDataSaver';
import type { ModeName, Tuned } from '../protocol';
import { Others, tuneTo } from './Others';
import { RdsInfo } from './RdsInfo';
import { StationInfo } from './StationInfo';
import { ViewOptions } from './ViewOptions';

/** Ancho mínimo en pantalla (px) para poder agarrar el filtro; con menos hay que acercar el zoom. */
const MIN_GRIP_PX = 24;

/** Espectro (arriba) y cascada (abajo). Clic para sintonizar, Ctrl+rueda para hacer zoom y
 *  arrastrar para moverse. La rueda ajusta la frecuencia sobre la cascada y corre el filtro
 *  sobre el espectro, donde también se lo puede arrastrar; el clic del medio lo restablece.
 *  En pantallas táctiles, el zoom es con dos dedos. */
export function Waterfall() {
  const glCanvas = useRef<HTMLCanvasElement>(null);
  const specCanvas = useRef<HTMLCanvasElement>(null);
  const box = useRef<HTMLDivElement>(null);
  const rx = useApp((s) => s.rx);
  const tunedOffset = useApp((s) => s.tunedOffset);
  const mode = useApp((s) => s.mode);
  const lowCut = useApp((s) => s.lowCut);
  const highCut = useApp((s) => s.highCut);
  const zoom = useApp((s) => s.zoom);
  const showSpectrum = useApp((s) => s.showSpectrum);
  const viewCenter = useApp((s) => s.viewCenter);
  const set = useApp((s) => s.set);
  const t = useT();
  const rxKey = viewKey(rx);
  // Vista actual en fracciones de la banda, para el dibujo (fuera de React).
  const viewRef = useRef({ start: 0, span: 1 });
  const drag = useRef<{
    x: number;
    center: number;
    moved: boolean;
    grip: Grip | null;
    /** La línea de otro oyente donde empezó el clic. */
    other: Pick<Tuned, 'freq' | 'mode'> | null;
    low: number;
    high: number;
  } | null>(null);
  // Dedos (o mouse) apoyados, y el pellizco en curso.
  const pointers = useRef(new Map<number, { x: number; y: number }>());
  const pinch = useRef<{ dist: number; zoom: number; anchor: number } | null>(null);
  const boxWidth = useWidth(box);

  const view = rx ? viewRange(rx.sample_rate, zoom, viewCenter) : { lo: 0, span: 1, center: 0 };
  if (rx) viewRef.current = { start: view.lo / rx.sample_rate + 0.5, span: view.span / rx.sample_rate };

  useDataSaver(boxWidth, viewRef.current.start, viewRef.current.span);

  useEffect(() => {
    let wf: WaterfallGl;
    try {
      wf = new WaterfallGl(glCanvas.current!);
    } catch (e) {
      set({ error: String(e) });
      return;
    }
    const offTheme = useTheme.subscribe(() => wf.setPalette(colors.palette));
    let last: Uint8Array | null = null;
    // Contraste automático: piso de ruido y picos de las últimas filas, suavizados.
    let lo = 0;
    let hi = 255;
    const hist = new Uint32Array(256);
    let lastView = '';
    let peak: Float32Array | null = null;
    const off = connection.onRow((row) => {
      wf.pushRow(row);
      last = row;
    });
    let raf = 0;
    const loop = () => {
      const v = viewRef.current;
      wf.setView(v.start, v.span);
      if (last && useApp.getState().wfAuto) {
        const [floor, peak] = levelsOf(last, hist, v.start, v.span);
        const tLo = Math.max(0, floor - 10);
        const tHi = Math.min(255, Math.max(peak + 15, tLo + 50));
        lo += (tLo - lo) * 0.1;
        hi += (tHi - hi) * 0.1;
      } else if (!useApp.getState().wfAuto) {
        lo = 0;
        hi = 255;
      }
      wf.setLevels(lo / 255, hi / 255);
      wf.draw();
      const key = `${v.start}/${v.span}`;
      if (key !== lastView) peak = null;
      lastView = key;
      if (last && specCanvas.current) peak = drawSpectrum(specCanvas.current, last, peak, v.start, v.span);
      last = null;
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => {
      off();
      offTheme();
      cancelAnimationFrame(raf);
    };
    // Se recrea al cambiar de receptor o perfil para limpiar la cascada.
  }, [rxKey, set]);

  // Al cambiar de perfil se vuelve a ver toda la banda.
  useEffect(startView, [rxKey]);

  // Si la sintonía sale de la vista (flechas, frecuencia escrita), la vista la sigue.
  useEffect(() => {
    const s = useApp.getState();
    if (!s.rx || s.zoom === 1 || justRestored()) return;
    const v = viewRange(s.rx.sample_rate, s.zoom, s.viewCenter);
    if (s.tunedOffset < v.lo || s.tunedOffset > v.lo + v.span) s.set({ viewCenter: s.tunedOffset });
  }, [tunedOffset]);

  // Rueda: sintonía sobre la cascada, filtro sobre el espectro, zoom con Ctrl (listener no pasivo para cancelar el scroll).
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const onWheel = (ev: WheelEvent) => {
      const s = useApp.getState();
      if (!s.rx) return;
      ev.preventDefault();
      const r = el.getBoundingClientRect();
      const overSpectrum = ev.clientY - r.top < (specCanvas.current?.clientHeight ?? 0);
      if (ev.ctrlKey) {
        zoomAt(ev.deltaY < 0 ? 2 : 0.5, (ev.clientX - r.left) / r.width);
        return;
      }
      if (!ev.deltaY) return;
      // En los modos con filtro fijo (WFM, digitales) la rueda sintoniza también sobre el espectro.
      if (overSpectrum && nudgeFilter(ev.deltaY < 0 ? 1 : -1)) return;
      tuneSteps((ev.deltaY < 0 ? 1 : -1) * (ev.shiftKey ? 10 : 1));
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, []);

  const offsetAt = (clientX: number) => {
    const r = box.current!.getBoundingClientRect();
    return view.lo + ((clientX - r.left) / r.width) * view.span;
  };

  const onPointerDown = (ev: React.PointerEvent<HTMLDivElement>) => {
    if (ev.button !== 0 || (ev.target as HTMLElement).closest('.zoom-bar')) return;
    // Con texto seleccionado, el navegador cortaría el arrastre para mover esa selección.
    window.getSelection()?.removeAllRanges();
    pointers.current.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
    ev.currentTarget.setPointerCapture(ev.pointerId);
    if (pointers.current.size > 1) {
      drag.current = null;
      const { dist, x } = spread(pointers.current);
      pinch.current = { dist, zoom, anchor: offsetAt(x) };
      return;
    }
    const grip = ((ev.target as HTMLElement).dataset.grip as Grip | undefined) ?? null;
    const line = (ev.target as HTMLElement).closest<HTMLElement>('.other')?.dataset;
    const other = line ? { freq: Number(line.freq), mode: line.mode as ModeName } : null;
    drag.current = { x: ev.clientX, center: view.center, moved: false, grip, other, low: lowCut, high: highCut };
  };
  const onPointerMove = (ev: React.PointerEvent<HTMLDivElement>) => {
    if (pointers.current.has(ev.pointerId)) pointers.current.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });
    if (pinch.current) {
      if (pointers.current.size < 2) return;
      const { dist, x } = spread(pointers.current);
      const r = box.current!.getBoundingClientRect();
      zoomTo((pinch.current.zoom * dist) / pinch.current.dist, pinch.current.anchor, (x - r.left) / r.width);
      return;
    }
    const d = drag.current;
    const touch = ev.pointerType === 'touch';
    if (!d || !rx || (zoom === 1 && !d.grip && !touch)) return;
    const dx = ev.clientX - d.x;
    // El dedo tiembla más que el mouse.
    if (!d.moved && Math.abs(dx) < (touch ? 10 : 4)) return;
    d.moved = true;
    const w = box.current!.clientWidth;
    if (d.grip) {
      dragFilter(d.grip, d.low, d.high, (dx / w) * view.span);
      return;
    }
    set({ viewCenter: viewRange(rx.sample_rate, zoom, d.center - (dx / w) * view.span).center });
  };
  const release = (ev: React.PointerEvent<HTMLDivElement>) => {
    pointers.current.delete(ev.pointerId);
    // Al levantar el segundo dedo no se sintoniza ni se arrastra: hay que apoyar de nuevo.
    if (!pointers.current.size) pinch.current = null;
  };
  const onPointerUp = (ev: React.PointerEvent<HTMLDivElement>) => {
    release(ev);
    const d = drag.current;
    drag.current = null;
    if (!d || d.moved || !rx) return;
    if (d.other) {
      tuneTo(d.other);
      return;
    }
    connection.tune(snapOffset(rx.center_hz, offsetAt(ev.clientX), currentStep(useApp.getState())));
  };

  const pos = (hz: number) => ((hz - view.lo) / view.span) * 100;
  const left = pos(tunedOffset + lowCut);
  const right = pos(tunedOffset + highCut);
  const grips = canShiftFilter(mode) && ((right - left) / 100) * boxWidth >= MIN_GRIP_PX;
  const max = rx ? maxZoom(rx.fft_size) : 1;

  return (
    <div
      ref={box}
      className={`waterfall ${zoom > 1 ? 'zoomed' : ''} ${showSpectrum ? '' : 'no-spectrum'}`}
      onMouseDown={(ev) => {
        // Clic del medio: filtro normal (y sin el desplazamiento automático del navegador).
        if (ev.button !== 1) return;
        ev.preventDefault();
        resetFilter();
      }}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={(ev) => {
        release(ev);
        drag.current = null;
      }}
      role="application"
      aria-label={t.waterfall.label}
    >
      {showSpectrum && <canvas ref={specCanvas} className="spectrum-canvas" />}
      <canvas ref={glCanvas} className="waterfall-canvas" />
      <div className="passband" style={{ left: `${left}%`, width: `${Math.max(0.15, right - left)}%` }}>
        {grips && (
          <>
            <div className="grip" data-grip="shift" title={t.waterfall.dragFilter} />
            <div className="grip low" data-grip="low" title={t.waterfall.dragEdge} />
            <div className="grip high" data-grip="high" title={t.waterfall.dragEdge} />
          </>
        )}
      </div>
      <Others lo={view.lo} span={view.span} />
      <div className="tune-marker" style={{ left: `${pos(tunedOffset)}%` }} />
      <RdsInfo />
      <StationInfo />
      <div className="zoom-bar" role="group" aria-label={t.waterfall.zoom}>
        <button className="chip" onClick={() => zoomAround(0.5)} disabled={zoom <= 1} title={t.waterfall.zoomOut}>
          −
        </button>
        <span className="zoom-value">{Math.round(zoom * 10) / 10}×</span>
        <button className="chip" onClick={() => zoomAround(2)} disabled={zoom >= max} title={t.waterfall.zoomIn}>
          +
        </button>
        <button
          className="chip whole"
          onClick={() => set({ zoom: 1, viewCenter: 0 })}
          disabled={zoom === 1}
          title={t.waterfall.wholeTitle}
        >
          {t.waterfall.whole}
        </button>
        <ViewOptions />
      </div>
    </div>
  );
}

/** Distancia entre los dos primeros dedos y su punto medio. */
function spread(pointers: Map<number, { x: number; y: number }>) {
  const [a, b] = [...pointers.values()];
  return { dist: Math.max(20, Math.hypot(a.x - b.x, a.y - b.y)), x: (a.x + b.x) / 2 };
}

/** Piso de ruido (percentil 20) y pico (percentil 99.5) de la parte visible de una fila. */
function levelsOf(row: Uint8Array, hist: Uint32Array, start: number, span: number): [number, number] {
  hist.fill(0);
  const a = Math.max(0, Math.floor(start * row.length));
  const b = Math.min(row.length, a + Math.round(span * row.length));
  for (let i = a; i < b; i++) hist[row[i]]++;
  const n = b - a;
  let acc = 0;
  let floor = 0;
  let peak = 255;
  for (let v = 0; v < 256; v++) {
    acc += hist[v];
    if (acc < n * 0.2) floor = v;
    if (acc >= n * 0.995) {
      peak = v;
      break;
    }
  }
  return [floor, peak];
}

/** Dibuja el espectro de la última fila: máximo por píxel y una línea de picos que decae. */
function drawSpectrum(
  c: HTMLCanvasElement,
  full: Uint8Array,
  peak: Float32Array | null,
  viewStart: number,
  viewSpan: number,
) {
  const first = Math.max(0, Math.floor(viewStart * full.length));
  const row = full.subarray(first, Math.min(full.length, first + Math.max(1, Math.round(viewSpan * full.length))));
  const dpr = window.devicePixelRatio || 1;
  const w = Math.round(c.clientWidth * dpr);
  const h = Math.round(c.clientHeight * dpr);
  if (c.width !== w || c.height !== h) {
    c.width = w;
    c.height = h;
  }
  if (!peak || peak.length !== w) peak = new Float32Array(w);
  const ctx = c.getContext('2d')!;
  ctx.clearRect(0, 0, w, h);

  ctx.strokeStyle = colors.grid;
  ctx.lineWidth = 1;
  for (let i = 1; i < 4; i++) {
    const y = Math.round((h * i) / 4) + 0.5;
    ctx.beginPath();
    ctx.moveTo(0, y);
    ctx.lineTo(w, y);
    ctx.stroke();
  }

  const binsPerPx = row.length / w;
  const grad = ctx.createLinearGradient(0, 0, 0, h);
  grad.addColorStop(0, colors.top);
  grad.addColorStop(1, colors.bottom);
  ctx.beginPath();
  ctx.moveTo(0, h);
  for (let x = 0; x < w; x++) {
    const a = Math.floor(x * binsPerPx);
    const b = Math.max(a + 1, Math.floor((x + 1) * binsPerPx));
    let m = 0;
    for (let i = a; i < b && i < row.length; i++) m = Math.max(m, row[i]);
    peak[x] = Math.max(m, peak[x] - 0.6);
    ctx.lineTo(x, h - (m / 255) * h);
  }
  ctx.lineTo(w, h);
  ctx.closePath();
  ctx.fillStyle = colors.fill;
  ctx.fill();
  ctx.strokeStyle = grad;
  ctx.lineWidth = dpr;
  ctx.stroke();

  ctx.beginPath();
  for (let x = 0; x < w; x++) ctx.lineTo(x, h - (peak[x] / 255) * h);
  ctx.strokeStyle = colors.peaks;
  ctx.stroke();
  return peak;
}
