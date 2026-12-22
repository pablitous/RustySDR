import { useMemo, useState } from 'react';
import { formatMHz } from '../format';
import { useT } from '../i18n';
import { useApp } from '../store';
import { MODE_LABELS } from '../tuning';
import { Icon } from './Icon';

const utc = (ms: number) => new Date(ms).toISOString().slice(11, 19);

/** Mensajes de los aviones (ACARS por AM, VDL2 o HFDL), el más nuevo arriba. */
export function AcarsPanel() {
  const mode = useApp((s) => s.mode);
  const decoded = useApp((s) => s.decoded);
  const problem = useApp((s) => (s.decoder.mode === s.mode ? s.decoder.problem : null));
  const dial = useApp((s) => (s.rx ? s.rx.center_hz + s.tunedOffset : 0));
  const set = useApp((s) => s.set);
  const t = useT();
  const [empty, setEmpty] = useState(false);

  const all = useMemo(() => decoded.filter((d) => d.mode === mode), [decoded, mode]);
  const rows = useMemo(() => all.filter((d) => empty || d.msg || d.lat !== undefined).reverse(), [all, empty]);
  const hidden = all.length - rows.length;
  // Los avisos de las estaciones de tierra no son de ningún avión.
  const planes = new Set(all.filter((d) => d.acars?.label !== 'SPDU').map((d) => d.callsign)).size;

  return (
    <aside className="decoded" aria-label={t.acars.label}>
      <header className="decoded-head">
        <div>
          <strong>{MODE_LABELS[mode]}</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
          <div className="muted small">{t.acars.counts(all.length, planes)}</div>
        </div>
        <div className="decoded-actions">
          <button
            className={`chip ${empty ? 'active' : ''}`}
            aria-pressed={empty}
            title={t.acars.emptyTitle}
            onClick={() => setEmpty(!empty)}
          >
            {t.acars.empty}
          </button>
          <button
            className="chip"
            onClick={() => set({ decoded: decoded.filter((d) => d.mode !== mode) })}
            disabled={!all.length}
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
          !problem && <p className="muted empty">{hidden ? t.acars.onlyEmpty(hidden) : t.acars.listening}</p>
        ) : (
          <ul className="aprs-list">
            {rows.map((d, i) => (
              <li key={`${d.time}-${rows.length - i}`} className="aprs">
                <div className="aprs-line">
                  <span className="num muted">{utc(d.time)}</span>
                  <b>{d.callsign ?? '—'}</b>
                  {d.acars?.flight && d.acars.flight !== d.callsign && <span>{d.acars.flight}</span>}
                  <span className="badge" title={t.acars.labelTitle}>
                    {(d.acars && t.acars.labels[d.acars.label]) ?? d.acars?.label}
                  </span>
                  {d.acars && (
                    <span className="right muted small" title={d.acars.downlink ? t.acars.down : t.acars.up}>
                      <Icon name="plane" size={14} /> <Icon name={d.acars.downlink ? 'down' : 'up'} size={14} />
                    </span>
                  )}
                </div>
                {d.msg && <div className="aprs-text call pager acars">{d.msg}</div>}
                {(d.acars?.more || d.lat !== undefined) && (
                  <div className="aprs-detail call">
                    {d.acars?.more && t.acars.more}
                    {d.lat !== undefined && (
                      <a className="loc" href={`/map?call=${d.callsign}`} target="rustysdr-map">
                        {t.ais.viewOnMap}
                      </a>
                    )}
                  </div>
                )}
              </li>
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}
