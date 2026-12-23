// Gráficos de las estadísticas. Todos con un solo color, el detalle al pasar el mouse o con las flechas
// del teclado, y los mismos números en una tabla.
import { useId, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { locale, useT } from '../i18n';
import { useWidth } from '../useWidth';

/** Un número redondo por arriba del máximo, y cada cuánto va una línea. */
export function scale(max: number): { top: number; step: number } {
  const rough = Math.max(max, 1) / 4;
  const unit = 10 ** Math.floor(Math.log10(rough));
  const step = Math.max(1, unit * ([1, 2, 5, 10].find((k) => k * unit >= rough) ?? 10));
  return { top: Math.ceil(Math.max(max, 1) / step) * step, step };
}

const number = (v: number) => v.toLocaleString(locale(), { maximumFractionDigits: v < 10 ? 1 : 0 });

export function ChartCard({ title, hint, head, rows, children }: {
  title: string;
  hint?: ReactNode;
  /** La tabla con los mismos datos. */
  head: string[];
  rows: (string | number)[][];
  children: ReactNode;
}) {
  const t = useT();
  return (
    <section className="card chart">
      <h2>{title}</h2>
      {hint && <p className="hint">{hint}</p>}
      {children}
      <details>
        <summary>{t.statistics.table}</summary>
        <DataTable head={head} rows={rows} />
      </details>
    </section>
  );
}

export function DataTable({ head, rows }: { head: string[]; rows: ReactNode[][] }) {
  return (
    <div className="table-scroll">
      <table>
        <thead>
          <tr>
            {head.map((h) => (
              <th key={h} scope="col">
                {h}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((r, i) => (
            <tr key={i}>
              {r.map((c, j) => (
                <td key={j}>{typeof c === 'number' ? number(c) : c}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

interface Tip {
  x: number;
  y: number;
  value: string;
  label: string;
}

function Tooltip({ tip, width }: { tip: Tip | null; width: number }) {
  // Cerca de los bordes se corre para no salirse.
  const x = tip ? Math.min(Math.max(tip.x, 70), Math.max(70, width - 70)) : 0;
  return (
    <div className="chart-tip" role="status" hidden={!tip} style={tip ? { left: x, top: tip.y } : undefined}>
      {tip && (
        <>
          <strong>{tip.value}</strong> <span>{tip.label}</span>
        </>
      )}
    </div>
  );
}

const HEIGHT = 170;
const TOP = 8;
const LEFT = 44;
const FOOT = 22;

/** Barras verticales: una por día o por hora. */
export function Columns({ title, data, format = number }: {
  title: string;
  /** `tick` es lo que va abajo; vacío = nada. */
  data: { value: number; label: string; tick: string }[];
  format?: (v: number) => string;
}) {
  const box = useRef<HTMLDivElement>(null);
  const width = useWidth(box);
  const id = useId();
  const [picked, setPicked] = useState<number | null>(null);
  const { top, step } = scale(Math.max(...data.map((d) => d.value)));
  const slot = Math.max(0, width - LEFT) / data.length;
  const bar = Math.min(24, Math.max(1, slot - 2));
  const y = (v: number) => TOP + (HEIGHT - TOP) * (1 - v / top);
  const lines = Array.from({ length: Math.round(top / step) + 1 }, (_, i) => i * step);
  // Los carteles de abajo no se pisan: de derecha a izquierda, los que entran.
  const ticks: number[] = [];
  let free = width;
  for (let i = data.length - 1; i >= 0; i--) {
    const half = data[i].tick.length * 3.4 + 4;
    const x = LEFT + (i + 0.5) * slot;
    if (!data[i].tick || x + half > free + 4 || x - half < 0) continue;
    ticks.push(i);
    free = x - half - 6;
  }
  const active = picked !== null && picked < data.length ? picked : null;
  const d = active === null ? null : data[active];
  const onKey = (e: KeyboardEvent) => {
    const to = { ArrowRight: (active ?? -1) + 1, ArrowLeft: (active ?? data.length) - 1, Home: 0, End: data.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    setPicked(Math.min(data.length - 1, Math.max(0, to)));
  };
  return (
    <div className="plot" ref={box}>
      {width > 0 && (
        <svg
          width={width}
          height={HEIGHT + FOOT}
          role="img"
          aria-labelledby={id}
          tabIndex={0}
          onKeyDown={onKey}
          onBlur={() => setPicked(null)}
          onPointerMove={(e) => {
            const i = Math.floor((e.clientX - e.currentTarget.getBoundingClientRect().left - LEFT) / slot);
            setPicked(i >= 0 && i < data.length ? i : null);
          }}
          onPointerLeave={() => setPicked(null)}
        >
          <title id={id}>{title}</title>
          {lines.map((v) => (
            <g key={v}>
              <line className={v ? 'grid' : 'base'} x1={LEFT} x2={width} y1={y(v)} y2={y(v)} />
              <text className="axis" x={LEFT - 8} y={y(v)} dy="0.32em" textAnchor="end">
                {format(v)}
              </text>
            </g>
          ))}
          {data.map((p, i) => {
            const h = HEIGHT - y(p.value);
            if (h <= 0) return null;
            const r = Math.min(4, h, bar / 2);
            const x = LEFT + (i + 0.5) * slot - bar / 2;
            return (
              <path
                key={i}
                className={`chart-bar ${active === i ? 'active' : ''}`}
                d={`M${x} ${HEIGHT}v${-(h - r)}q0 ${-r} ${r} ${-r}h${bar - 2 * r}q${r} 0 ${r} ${r}v${h - r}z`}
              />
            );
          })}
          {ticks.map((i) => (
            <text key={i} className="axis" x={LEFT + (i + 0.5) * slot} y={HEIGHT + 16} textAnchor="middle">
              {data[i].tick}
            </text>
          ))}
        </svg>
      )}
      <Tooltip
        width={width}
        tip={d && { x: LEFT + (active! + 0.5) * slot, y: y(d.value), value: format(d.value), label: d.label }}
      />
    </div>
  );
}

/** Barras horizontales, de mayor a menor. */
export function Bars({ rows, format = number }: { rows: { name: string; value: number }[]; format?: (v: number) => string }) {
  const max = Math.max(...rows.map((r) => r.value), 0) || 1;
  return (
    <ul className="bars">
      {rows.map((r) => (
        <li key={r.name}>
          <span className="name">{r.name}</span>
          <span className="track">
            <i style={{ width: `${(r.value / max) * 100}%` }} />
            <b>{format(r.value)}</b>
          </span>
        </li>
      ))}
    </ul>
  );
}

/** Una fila por banda y una columna por hora; el color va de nada a la mejor hora de esa fila. */
export function HourGrid({ title, rows, describe }: {
  title: string;
  rows: { name: string; hours: number[] }[];
  describe: (row: string, hour: number, value: number) => { value: string; label: string };
}) {
  const t = useT();
  const box = useRef<HTMLDivElement>(null);
  const width = useWidth(box);
  const [picked, setPicked] = useState<[number, number] | null>(null);
  const label = Math.min(92, width * 0.24);
  const cell = Math.max(0, width - label) / 24;
  const row = 26;
  const active = picked && picked[0] < rows.length ? picked : null;
  const onKey = (e: KeyboardEvent) => {
    const move = { ArrowRight: [0, 1], ArrowLeft: [0, -1], ArrowDown: [1, 0], ArrowUp: [-1, 0] }[e.key];
    if (!move) return;
    e.preventDefault();
    const [r, h] = active ?? [0, -1];
    const clamp = (v: number, max: number) => Math.min(max, Math.max(0, v));
    setPicked([clamp(r + move[0], rows.length - 1), clamp(h + move[1], 23)]);
  };
  return (
    <>
      <div className="plot" ref={box}>
        {width > 0 && (
          <svg
            width={width}
            height={rows.length * row + FOOT}
            role="img"
            aria-label={title}
            tabIndex={0}
            onKeyDown={onKey}
            onBlur={() => setPicked(null)}
            onPointerMove={(e) => {
              const b = e.currentTarget.getBoundingClientRect();
              const h = Math.floor((e.clientX - b.left - label) / cell);
              const r = Math.floor((e.clientY - b.top) / row);
              setPicked(h >= 0 && h < 24 && r >= 0 && r < rows.length ? [r, h] : null);
            }}
            onPointerLeave={() => setPicked(null)}
          >
            {rows.map((r, i) => {
              const max = Math.max(...r.hours) || 1;
              return (
                <g key={r.name}>
                  <text className="axis name" x={0} y={i * row + row / 2} dy="0.32em">
                    {r.name}
                  </text>
                  {r.hours.map((v, h) => (
                    <rect
                      key={h}
                      className={`chart-cell ${active?.[0] === i && active[1] === h ? 'active' : ''} ${v ? '' : 'zero'}`}
                      x={label + h * cell + 1}
                      y={i * row + 1}
                      width={Math.max(1, cell - 2)}
                      height={row - 2}
                      rx={3}
                      style={v ? { fillOpacity: 0.18 + 0.82 * (v / max) } : undefined}
                    />
                  ))}
                </g>
              );
            })}
            {[0, 6, 12, 18].map((h) => (
              <text key={h} className="axis" x={label + h * cell + 1} y={rows.length * row + 16}>
                {`${String(h).padStart(2, '0')} h`}
              </text>
            ))}
          </svg>
        )}
        <Tooltip
          width={width}
          tip={
            active && {
              x: label + (active[1] + 0.5) * cell,
              y: active[0] * row,
              ...describe(rows[active[0]].name, active[1], rows[active[0]].hours[active[1]]),
            }
          }
        />
      </div>
      <p className="grid-key">
        {t.statistics.none} <i className="zero" />
        {[0.18, 0.45, 0.72, 1].map((o) => (
          <i key={o} style={{ opacity: o }} />
        ))}{' '}
        {t.statistics.bestHour}
      </p>
    </>
  );
}

export function Tiles({ items }: { items: { label: string; value: string; note?: string }[] }) {
  return (
    <dl className="tiles">
      {items.map((i) => (
        <div className="card" key={i.label}>
          <dt>{i.label}</dt>
          <dd>{i.value}</dd>
          {i.note && <small>{i.note}</small>}
        </div>
      ))}
    </dl>
  );
}
