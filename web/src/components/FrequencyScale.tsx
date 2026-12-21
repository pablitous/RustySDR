import { useApp } from '../store';
import { formatShort } from '../format';
import { viewRange } from '../tuning';

/** Escala de frecuencias bajo el espectro (sigue al zoom), con números cada paso "redondo" y rayitas intermedias. */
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
  // Diez divisiones por número: la del medio, un poco más larga.
  const minor = step / 10;
  const ticks: { f: number; kind: 'major' | 'mid' | 'minor' }[] = [];
  for (let i = Math.ceil(lo / minor); i * minor <= hi; i++) {
    ticks.push({ f: i * minor, kind: i % 10 === 0 ? 'major' : i % 5 === 0 ? 'mid' : 'minor' });
  }
  return (
    <div className="scale" aria-hidden>
      {ticks.map(({ f, kind }) => (
        <span key={f} className={`tick ${kind}`} style={{ left: `${((f - lo) / v.span) * 100}%` }}>
          {kind === 'major' && formatShort(f)}
        </span>
      ))}
    </div>
  );
}
