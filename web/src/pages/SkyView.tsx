import { useId, useState, type PointerEvent } from 'react';
import { clock } from '../format';
import { useT } from '../i18n';
import type { Pass, SatelliteNow } from '../satellites';

const R = 100;
/** El cielo visto desde abajo como en un mapa: el centro es arriba de todo y el borde, el horizonte. */
const at = ([az, el]: [number, number]) => {
  const d = ((90 - Math.max(0, el)) / 90) * R;
  const a = (az * Math.PI) / 180;
  return { x: d * Math.sin(a), y: -d * Math.cos(a) };
};

/** Por dónde cruza el cielo un pase. */
export function SkyView({ pass, now }: { pass: Pass; now?: SatelliteNow }) {
  const t = useT();
  const s_ = t.satellites;
  const id = useId();
  const [picked, setPicked] = useState<number | null>(null);
  const points = pass.path.map(at);
  const last = points.length - 1;
  const when = (i: number) => pass.start + ((pass.end - pass.start) * i) / last;
  const describe = (i: number) => `${clock(when(i))} · ${Math.round(pass.path[i][1])}° ${s_.toward(pass.path[i][0])}`;
  const flying = now && now.azimuth !== null && now.elevation !== null && now.elevation > 0;

  const onMove = (e: PointerEvent<SVGSVGElement>) => {
    const box = e.currentTarget.getBoundingClientRect();
    const scale = 260 / box.width;
    const x = (e.clientX - box.left) * scale - 130;
    const y = (e.clientY - box.top) * scale - 130;
    let best = 0;
    points.forEach((p, i) => {
      if (Math.hypot(p.x - x, p.y - y) < Math.hypot(points[best].x - x, points[best].y - y)) best = i;
    });
    setPicked(best);
  };
  const p = picked === null ? null : points[picked];
  return (
    <figure className="sky">
      <svg
        viewBox="-130 -130 260 260"
        role="img"
        aria-labelledby={id}
        tabIndex={0}
        onPointerMove={onMove}
        onPointerLeave={() => setPicked(null)}
        onBlur={() => setPicked(null)}
        onKeyDown={(e) => {
          const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
          if (!step) return;
          e.preventDefault();
          setPicked((i) => Math.min(last, Math.max(0, i === null ? 0 : i + step)));
        }}
      >
        <title id={id}>{s_.skyTitle(pass.name, clock(pass.start), clock(pass.end), Math.round(pass.max_elevation))}</title>
        {[0, 30, 60].map((el) => (
          <circle key={el} className="grid" r={((90 - el) / 90) * R} />
        ))}
        <path className="grid" d={`M0 ${-R}V${R}M${-R} 0H${R}`} />
        {[0, 90, 180, 270].map((az) => {
          const a = (az * Math.PI) / 180;
          return (
            <text key={az} className="point" x={(R + 14) * Math.sin(a)} y={-(R + 14) * Math.cos(a)}>
              {s_.compass[az / 45]}
            </text>
          );
        })}
        {[30, 60].map((el) => (
          <text key={el} className="degrees" x={3} y={-((90 - el) / 90) * R + 9}>
            {el}°
          </text>
        ))}
        <polyline className="path" points={points.map((q) => `${q.x.toFixed(1)},${q.y.toFixed(1)}`).join(' ')} />
        <circle className="start" cx={points[0].x} cy={points[0].y} r={4} />
        <circle className="end" cx={points[last].x} cy={points[last].y} r={4} />
        {flying && <circle className="now" {...(({ x, y }) => ({ cx: x, cy: y }))(at([now.azimuth!, now.elevation!]))} r={6} />}
        {p && <circle className="picked" cx={p.x} cy={p.y} r={5} />}
      </svg>
      <figcaption>
        {picked === null ? (
          <>
            <span>
              <i className="start" /> {s_.rises} {describe(0)}
            </span>
            <span>
              <i className="end" /> {s_.sets} {describe(last)}
            </span>
          </>
        ) : (
          <strong>{describe(picked)}</strong>
        )}
      </figcaption>
    </figure>
  );
}
