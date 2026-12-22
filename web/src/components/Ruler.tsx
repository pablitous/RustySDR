import { useEffect, useRef } from 'react';
import { byChannel, useStations, useStationText, type Channel, type Station } from '../broadcasts';
import { connection } from '../connection';
import { dragFilter, nudgeFilter, resetFilter, type Grip } from '../filter';
import { formatMHz, formatShort } from '../format';
import { useT } from '../i18n';
import type { BandplanMark, Bookmark } from '../protocol';
import { useApp } from '../store';
import { MODE_LABELS, canShiftFilter, viewRange } from '../tuning';
import { useWidth } from '../useWidth';
import { zoomAt } from '../zoom';
import { FrequencyScale } from './FrequencyScale';

/** Regla sobre el espectro: bandas, bookmarks, filtro y frecuencias. Sigue al zoom. */
export function Ruler() {
  const box = useRef<HTMLDivElement>(null);
  const width = useWidth(box);
  const showBands = useApp((s) => s.showBands);
  const showMarks = useApp((s) => s.showMarks);
  const showStations = useApp((s) => s.showStations);

  // Rueda: corre el filtro, o zoom con Ctrl (listener no pasivo para cancelar el scroll).
  useEffect(() => {
    const el = box.current!;
    const onWheel = (ev: WheelEvent) => {
      ev.preventDefault();
      const r = el.getBoundingClientRect();
      if (ev.ctrlKey) zoomAt(ev.deltaY < 0 ? 2 : 0.5, (ev.clientX - r.left) / r.width);
      else if (ev.deltaY) nudgeFilter(ev.deltaY < 0 ? 1 : -1);
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, []);

  return (
    <div
      ref={box}
      className="ruler"
      onMouseDown={(ev) => {
        if (ev.button !== 1) return;
        ev.preventDefault();
        resetFilter();
      }}
    >
      {showBands && <Bands />}
      {(showMarks || showStations) && <Marks width={width} />}
      <FilterCurve width={width} />
      <FrequencyScale />
    </div>
  );
}

/** Parte visible en frecuencias absolutas. */
function useVisible() {
  const rx = useApp((s) => s.rx);
  const zoom = useApp((s) => s.zoom);
  const viewCenter = useApp((s) => s.viewCenter);
  if (!rx) return null;
  const v = viewRange(rx.sample_rate, zoom, viewCenter);
  return { rx, lo: rx.center_hz + v.lo, span: v.span };
}

function Bands() {
  const t = useT();
  const plan = useApp((s) => s.bandplan);
  const v = useVisible();
  if (!plan || !v) return <div className="bands" />;
  const hi = v.lo + v.span;
  return (
    <div className="bands">
      {plan.bands
        .filter((b) => b.low_hz < hi && b.high_hz > v.lo)
        // Las más angostas quedan encima de las que las contienen.
        .sort((a, b) => b.high_hz - b.low_hz - (a.high_hz - a.low_hz))
        .map((b) => {
          const from = Math.max(b.low_hz, v.lo);
          const to = Math.min(b.high_hz, hi);
          return (
            <div
              key={`${b.name}${b.low_hz}`}
              className={`band ${b.tag}`}
              style={{ left: `${((from - v.lo) / v.span) * 100}%`, width: `${((to - from) / v.span) * 100}%` }}
              title={`${b.name} · ${formatShort(b.low_hz)} – ${formatShort(b.high_hz)}${t.ruler.tag(b.tag)}`}
            >
              {b.name}
            </div>
          );
        })}
    </div>
  );
}

type Mark = BandplanMark | Bookmark | Channel;
const MARK_ROWS = 2;
const markWidth = (m: Mark) => Math.min(76, 12 + 6.5 * m.name.length);

function Marks({ width }: { width: number }) {
  const t = useT();
  const plan = useApp((s) => s.bandplan);
  const personal = useApp((s) => s.bookmarks);
  const showMarks = useApp((s) => s.showMarks);
  const showStations = useApp((s) => s.showStations);
  const stations = useStations(showStations);
  const text = useStationText();
  const v = useVisible();
  if (!v || !width) return <div className="marks" />;
  // Cada etiqueta va en la primera fila con lugar; si no hay, se encima en la última (se ve al pasar el mouse).
  const ends = new Array<number>(MARK_ROWS).fill(-Infinity);
  const all: Mark[] = [
    ...(showMarks ? [...personal, ...(plan?.marks ?? [])] : []),
    ...byChannel(stations ?? [], v.lo, v.lo + v.span),
  ];
  const describe = (s: Station) =>
    [s.station, text.languages(s), text.site(s.site), text.target(s), text.hours(s)]
      .filter(Boolean)
      .join(' · ');
  const placed = all
    .filter((m) => m.freq_hz >= v.lo && m.freq_hz <= v.lo + v.span)
    .sort((a, b) => a.freq_hz - b.freq_hz)
    .flatMap((m) => {
      const x = ((m.freq_hz - v.lo) / v.span) * width;
      const w = markWidth(m);
      const free = ends.findIndex((e) => x - w / 2 >= e);
      // Las emisoras son muchas: las que no entran aparecen al acercar el zoom.
      if (free < 0 && 'stations' in m) return [];
      const row = free < 0 ? MARK_ROWS - 1 : free;
      ends[row] = x + w / 2 + 2;
      return [{ m, x, row }];
    });
  return (
    <div className="marks">
      {placed.map(({ m, x, row }, i) => (
        <button
          key={`${m.freq_hz}${m.name}${i}`}
          className={`mark ${'stations' in m ? 'station' : 'id' in m ? 'personal' : m.dial ? 'dial' : ''}`}
          // La fila 0 es la de abajo, pegada a la escala.
          style={{ left: x, bottom: row * 18, maxWidth: markWidth(m) }}
          title={[
            !('stations' in m) && m.name,
            `${formatMHz(m.freq_hz)} MHz · ${MODE_LABELS[m.mode]}`,
            'signal' in m && m.signal !== m.mode && t.ruler.notDecoded(m.signal.toUpperCase(), MODE_LABELS[m.mode]),
            'stations' in m ? m.stations.map(describe).join('\n') : m.description,
          ]
            .filter(Boolean)
            .join('\n')}
          onClick={() => connection.tune(m.freq_hz - v.rx.center_hz, m.mode)}
        >
          {m.name}
        </button>
      ))}
    </div>
  );
}

/** Espacio (px) que ocupa el filtro normal del modo cuando a escala real no se vería. */
const CURVE_PX = 34;

/** El filtro como una curva sobre la frecuencia sintonizada. Con poco zoom se dibuja ampliado,
 *  para que siempre se pueda ver y arrastrar. */
function FilterCurve({ width }: { width: number }) {
  const t = useT();
  const mode = useApp((s) => s.mode);
  const modes = useApp((s) => s.modes);
  const lowCut = useApp((s) => s.lowCut);
  const highCut = useApp((s) => s.highCut);
  const tunedOffset = useApp((s) => s.tunedOffset);
  const drag = useRef<{ x: number; grip: Grip; low: number; high: number } | null>(null);
  const v = useVisible();
  if (!v || !width) return <div className="filter-strip" />;

  const base = modes.find((m) => m.name === mode);
  const [baseLow, baseHigh] = base ? [base.low_cut, base.high_cut] : [lowCut, highCut];
  // Cuenta también la distancia a la portadora, para que un filtro alejado (WSPR) no se dibuje lejos de ella.
  const reach = Math.max(baseHigh - baseLow, Math.abs(baseLow), Math.abs(baseHigh));
  const hzPerPx = Math.min(v.span / width, reach / CURVE_PX);
  const x0 = ((v.rx.center_hz + tunedOffset - v.lo) / v.span) * width;
  const a = x0 + lowCut / hzPerPx;
  const b = x0 + highCut / hzPerPx;
  const slope = Math.min(5, (b - a) / 3);
  const movable = canShiftFilter(mode);
  // Con el dedo, los bordes se agarran desde más lejos.
  const edge = matchMedia('(pointer: coarse)').matches ? 24 : 8;

  return (
    <div
      className={`filter-strip ${movable ? 'movable' : ''}`}
      title={movable ? t.ruler.filterTitle : undefined}
      onPointerDown={(ev) => {
        const grip = (ev.target as Element).getAttribute('data-grip') as Grip | null;
        if (ev.button !== 0 || !grip || !movable) return;
        window.getSelection()?.removeAllRanges();
        drag.current = { x: ev.clientX, grip, low: lowCut, high: highCut };
        ev.currentTarget.setPointerCapture(ev.pointerId);
      }}
      onPointerMove={(ev) => {
        const d = drag.current;
        if (d) dragFilter(d.grip, d.low, d.high, (ev.clientX - d.x) * hzPerPx);
      }}
      onPointerUp={() => (drag.current = null)}
      onPointerCancel={() => (drag.current = null)}
    >
      <svg width={width} height={20} aria-hidden>
        <path className="curve" d={`M${a - slope} 18 L${a + slope} 4 H${b - slope} L${b + slope} 18`} />
        <line className="carrier" x1={x0} x2={x0} y1={12} y2={20} />
        <rect data-grip="shift" x={a} y={0} width={b - a} height={20} />
        <rect data-grip="low" x={a - edge} y={0} width={edge + 4} height={20} />
        <rect data-grip="high" x={b - 4} y={0} width={edge + 4} height={20} />
        <text x={a - slope - 6} y={14} textAnchor="end">
          {lowCut}
        </text>
        <text x={b + slope + 6} y={14}>
          {highCut}
        </text>
      </svg>
    </div>
  );
}
