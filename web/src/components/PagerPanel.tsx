import { useMemo, useState } from 'react';
import { formatMHz } from '../format';
import { useT } from '../i18n';
import { useApp } from '../store';

const utc = (ms: number) => new Date(ms).toISOString().slice(11, 19);

/** Mensajes de pagers (POCSAG), el más nuevo arriba. */
export function PagerPanel() {
  const decoded = useApp((s) => s.decoded);
  const dial = useApp((s) => (s.rx ? s.rx.center_hz + s.tunedOffset : 0));
  const set = useApp((s) => s.set);
  const t = useT();
  const [tones, setTones] = useState(false);

  const all = useMemo(() => decoded.filter((d) => d.mode === 'pocsag'), [decoded]);
  const rows = useMemo(() => all.filter((d) => tones || d.pager?.kind !== 'tone').reverse(), [all, tones]);
  const hidden = all.length - rows.length;

  return (
    <aside className="decoded" aria-label={t.pager.label}>
      <header className="decoded-head">
        <div>
          <strong>POCSAG</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
          <div className="muted small">{t.pager.counts(all.length, new Set(all.map((d) => d.callee)).size)}</div>
        </div>
        <div className="decoded-actions">
          <button
            className={`chip ${tones ? 'active' : ''}`}
            aria-pressed={tones}
            title={t.pager.tonesTitle}
            onClick={() => setTones(!tones)}
          >
            {t.pager.tones}
          </button>
          <button
            className="chip"
            onClick={() => set({ decoded: decoded.filter((d) => d.mode !== 'pocsag') })}
            disabled={!all.length}
          >
            {t.common.clear}
          </button>
        </div>
      </header>
      <div className="decoded-list">
        {rows.length === 0 ? (
          <p className="muted empty">{hidden ? t.pager.onlyTones(hidden) : t.pager.listening}</p>
        ) : (
          <ul className="aprs-list">
            {rows.map((d, i) => (
              <li key={`${d.time}-${rows.length - i}`} className="aprs">
                <div className="aprs-line">
                  <span className="num muted">{utc(d.time)}</span>
                  <b className="num">{d.callee}</b>
                  {d.pager && d.pager.kind !== 'text' && <span className="badge">{t.pager.kinds[d.pager.kind]}</span>}
                  {d.pager && (
                    <span className="right muted small" title={t.pager.functionTitle}>
                      {t.pager.detail(d.pager.function, d.pager.baud)}
                    </span>
                  )}
                </div>
                {d.msg && <div className="aprs-text call pager">{d.msg}</div>}
              </li>
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}
