import { type CSSProperties, useState } from 'react';
import type { SpotMode } from '../protocol';
import { MODE_LABELS } from '../tuning';
import { Icon } from '../components/Icon';
import { useT } from '../i18n';

/** Lugar que hace falta debajo del botón para abrir la lista hacia ahí (píxeles). */
const ROOM = 220;

/** Qué modos se ven en el mapa: una lista que se abre encima, para que el panel no crezca con cada modo. */
export function ModesFilter({
  modes,
  chosen,
  colors,
  onChange,
}: {
  /** Los que tienen alguna estación. */
  modes: SpotMode[];
  chosen: Set<SpotMode>;
  colors: Record<SpotMode, string>;
  onChange: (modes: SpotMode[], on: boolean) => void;
}) {
  const t = useT();
  const [place, setPlace] = useState<CSSProperties | null>(null);
  const count = modes.filter((m) => chosen.has(m)).length;
  const toggle = (button: HTMLElement) => {
    if (place) return setPlace(null);
    // Fija en la pantalla: el panel recorta lo que se le sale.
    const r = button.getBoundingClientRect();
    const below = innerHeight - r.bottom - 12;
    const box = { left: r.left, width: r.width };
    setPlace(
      below >= ROOM || below >= r.top
        ? { ...box, top: r.bottom + 4, maxHeight: below }
        : { ...box, bottom: innerHeight - r.top + 4, maxHeight: r.top - 12 },
    );
  };
  return (
    <div onKeyDown={(e) => e.key === 'Escape' && setPlace(null)}>
      <button className="map-select" aria-haspopup="dialog" aria-expanded={!!place} onClick={(e) => toggle(e.currentTarget)}>
        {count === modes.length ? t.map.allModes : count === 0 ? t.map.noModes : t.map.someModes(count, modes.length)}
        <Icon name="next" size={14} />
      </button>
      {place && (
        <>
          <div className="popover-backdrop" onClick={() => setPlace(null)} />
          <div className="map-modes" role="dialog" aria-label={t.map.modes} style={place}>
            <label className="check all">
              <input
                type="checkbox"
                checked={count === modes.length}
                ref={(el) => void (el && (el.indeterminate = count > 0 && count < modes.length))}
                onChange={() => onChange(modes, count < modes.length)}
              />
              {t.map.allModes}
            </label>
            {modes.map((m) => (
              <label key={m} className="check">
                <input type="checkbox" checked={chosen.has(m)} onChange={() => onChange([m], !chosen.has(m))} />
                <span className="swatch" style={{ background: colors[m] }} /> {MODE_LABELS[m]}
              </label>
            ))}
          </div>
        </>
      )}
    </div>
  );
}
