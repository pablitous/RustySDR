import { useEffect, useMemo, useState } from 'react';
import { goTo } from '../bookmarks';
import { formatMHz } from '../format';
import { useT } from '../i18n';
import type { Decoded, SkimmerModeName } from '../protocol';
import { useApp } from '../store';
import { MODE_LABELS } from '../tuning';

/** Sin novedades en este tiempo, la estación se ve apagada; y más tarde se saca. */
const QUIET_MS = 15_000;
const GONE_MS = 5 * 60_000;

/** Lo que se va leyendo en cada frecuencia, ordenado como en la banda. */
export function SkimmerPanel() {
  const mode = useApp((s) => s.mode) as SkimmerModeName;
  const decoded = useApp((s) => s.decoded);
  const problem = useApp((s) => (s.decoder.mode === s.mode ? s.decoder.problem : null));
  const dial = useApp((s) => (s.rx ? s.rx.center_hz + s.tunedOffset : 0));
  const set = useApp((s) => s.set);
  const t = useT();
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 5_000);
    return () => clearInterval(id);
  }, []);
  const rows = useMemo(
    () => decoded.filter((d) => d.mode === mode && now - d.time < GONE_MS).sort((a, b) => a.freq - b.freq),
    [decoded, mode, now],
  );
  const listen = (d: Decoded) => goTo({ freq_hz: d.freq, mode: mode === 'cwskimmer' ? 'cwdecoder' : 'rtty170' });

  return (
    <aside className="decoded" aria-label={t.skimmer.label}>
      <header className="decoded-head">
        <div>
          <strong>{MODE_LABELS[mode]}</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
          <div className="muted small">
            {t.skimmer.count(rows.length)} · {t.skimmer.range}
          </div>
        </div>
        <div className="decoded-actions">
          <button
            className="chip"
            onClick={() => set({ decoded: decoded.filter((d) => d.mode !== mode) })}
            disabled={!rows.length}
          >
            {t.common.clear}
          </button>
        </div>
      </header>
      {problem && (
        <div className="decoded-problem" role="alert">
          {problem}
        </div>
      )}
      <div className="decoded-list">
        {rows.length === 0 ? (
          !problem && <p className="muted empty">{t.skimmer.listening[mode]}</p>
        ) : (
          <ul className="skimmer">
            {rows.map((d) => (
              <li key={d.freq}>
                <button
                  className={now - d.time > QUIET_MS ? 'quiet' : ''}
                  onClick={() => listen(d)}
                  title={t.skimmer.goTo}
                >
                  <span className="num">{(d.freq / 1000).toFixed(2)}</span>
                  <b>{d.callsign}</b>
                  {/* Lo último es lo que importa: si no entra, se corta el principio. */}
                  <span className="skimmer-text">
                    <bdi>{d.msg}</bdi>
                  </span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}
