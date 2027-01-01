import { connection } from '../connection';
import { formatShort } from '../format';
import { useT } from '../i18n';
import type { Tuned } from '../protocol';
import { useApp } from '../store';
import { MODE_LABELS } from '../tuning';
import { Icon } from './Icon';

/** Sintoniza lo que escucha otro: su frecuencia exacta y su modo. */
export function tuneTo({ freq, mode }: Pick<Tuned, 'freq' | 'mode'>) {
  const { rx } = useApp.getState();
  if (rx) connection.tune(freq - rx.center_hz, mode);
}

/** Una línea en cada frecuencia que escuchan los demás. El clic lo atiende la cascada, que así
 *  también se puede arrastrar desde una línea; acá solo se atiende el teclado. */
export function Others({ lo, span }: { lo: number; span: number }) {
  const t = useT();
  const others = useApp((s) => (s.showOthers ? s.others : null));
  const center = useApp((s) => s.rx?.center_hz ?? 0);
  const tunedOffset = useApp((s) => s.tunedOffset);
  return others?.map((o) => {
    const at = (o.freq - center - lo) / span;
    if (at < 0 || at > 1) return null;
    const label = t.others.line(`${formatShort(o.freq)} · ${MODE_LABELS[o.mode] ?? o.mode}`, o.count);
    return (
      <button
        key={`${o.freq}/${o.mode}`}
        // En la frecuencia propia no hay adónde ir, y taparía el borde del filtro.
        className={`other ${o.freq - center === tunedOffset ? 'here' : ''}`}
        style={{ left: `${at * 100}%` }}
        data-freq={o.freq}
        data-mode={o.mode}
        aria-label={label}
        title={label}
        onClick={(ev) => ev.detail === 0 && tuneTo(o)}
      >
        <span className="other-tag">
          <Icon name="headphones" size={13} />
          {o.count > 1 && o.count}
        </span>
      </button>
    );
  });
}
