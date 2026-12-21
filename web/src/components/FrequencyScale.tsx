import { useApp } from '../store';
import { formatShort } from '../format';
import { viewRange } from '../tuning';

/** Escala de frecuencias bajo el espectro (sigue al zoom), con marcas cada paso "redondo". */
export function FrequencyScale() {
  const rx = useApp((s) => s.rx);
  const zoom = useApp((s) => s.zoom);
  const viewCenter = useApp((s) => s.viewCenter);
  if (!rx) return <div className="scale" />;
  const v = viewRange(rx.sample_rate, zoom, viewCenter);
  const lo = rx.center_hz + v.lo;
  const hi = lo + v.span;
  const target = v.span / 8;
  const pow = 10 ** Math.floor(Math.log10(target));
  const step = [1, 2, 5, 10].map((m) => m * pow).find((s) => s >= target) ?? pow * 10;
  const ticks: number[] = [];
  for (let f = Math.ceil(lo / step) * step; f <= hi; f += step) ticks.push(f);
  return (
    <div className="scale" aria-hidden>
      {ticks.map((f) => (
        <span key={f} className="tick" style={{ left: `${((f - lo) / v.span) * 100}%` }}>
          {formatShort(f)}
        </span>
      ))}
    </div>
  );
}
