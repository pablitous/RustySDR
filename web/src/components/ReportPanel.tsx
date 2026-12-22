import { useMemo } from 'react';
import { formatMHz } from '../format';
import { currentLang, useT } from '../i18n';
import { useApp } from '../store';
import { MODE_LABELS } from '../tuning';
import type { ReportModeName } from '../protocol';

const utc = (ms: number) => new Date(ms).toISOString().slice(11, 19);

/** Avisos sueltos (DSC, SELCAL, tonos, EAS), el más nuevo arriba. El servidor los manda ya redactados. */
export function ReportPanel() {
  const mode = useApp((s) => s.mode);
  const decoded = useApp((s) => s.decoded);
  const dial = useApp((s) => (s.rx ? s.rx.center_hz + s.tunedOffset : 0));
  const set = useApp((s) => s.set);
  const t = useT();
  const lang = currentLang();
  const rows = useMemo(() => decoded.filter((d) => d.mode === mode).reverse(), [decoded, mode]);

  return (
    <aside className="decoded" aria-label={t.report.label}>
      <header className="decoded-head">
        <div>
          <strong>{MODE_LABELS[mode]}</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
          <div className="muted small">{t.report.count(rows.length)}</div>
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
      <div className="decoded-list">
        {rows.length === 0 ? (
          <p className="muted empty">{t.report.listening[mode as ReportModeName]}</p>
        ) : (
          <ul className="aprs-list">
            {rows.map((d, i) => (
              <li key={`${d.time}-${rows.length - i}`} className={`aprs ${d.report?.alert ? 'alert' : ''}`}>
                <div className="aprs-line">
                  <span className="num muted">{utc(d.time)}</span>
                  <b>{d.report?.title[lang]}</b>
                  {d.lat !== undefined && (
                    <a className="loc right" href={`/map?call=${d.callsign}`} target="rustysdr-map">
                      {t.ais.viewOnMap}
                    </a>
                  )}
                </div>
                <dl className="report" title={d.msg}>
                  {d.report?.fields.map(([name, value], k) => (
                    <div key={k}>
                      <dt>{name[lang]}</dt>
                      <dd>{value[lang]}</dd>
                    </div>
                  ))}
                </dl>
              </li>
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}
