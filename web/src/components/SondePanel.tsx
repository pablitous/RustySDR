import { useEffect, useMemo, useState } from 'react';
import { useApp } from '../store';
import type { Decoded, SondeInfo } from '../protocol';
import { type Dict, useT } from '../i18n';
import { formatMHz } from '../format';
import { num, sondeFlight, sondeSensors } from '../sondeText';
import { Icon } from './Icon';

/** Radiosondas: los globos meteorológicos, la última en oírse arriba. */
export function SondePanel() {
  const t = useT();
  const decoded = useApp((s) => s.decoded);
  const set = useApp((s) => s.set);
  const problem = useApp((s) => (s.decoder.mode === s.mode ? s.decoder.problem : null));
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, []);
  const list = useMemo(() => decoded.filter((d) => d.sonde).sort((a, b) => b.time - a.time), [decoded]);

  return (
    <aside className="decoded" aria-label={t.sondes.label}>
      <header className="decoded-head">
        <div>
          <strong>{t.sondes.label}</strong>
          <div className="muted small">{t.sondes.count(list.length)}</div>
        </div>
        <div className="decoded-actions">
          <button
            className="chip"
            onClick={() => set({ decoded: decoded.filter((d) => !d.sonde) })}
            disabled={!list.length}
          >
            {t.common.clear}
          </button>
          <a className="chip" href="/map" target="rustysdr-map" title={t.sondes.mapTitle}>
            <Icon name="map" size={14} /> {t.common.map}
          </a>
        </div>
      </header>
      {problem && (
        <div className="decoded-problem" role="alert">
          {problem}
        </div>
      )}
      <div className="decoded-list">
        {list.length === 0 ? (
          !problem && <p className="muted empty">{t.sondes.listening}</p>
        ) : (
          <ul className="aprs-list">
            {list.map((d) => (
              <Sonde key={d.callsign} d={d} s={d.sonde!} now={now} t={t} />
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}

function Sonde({ d, s, now, t }: { d: Decoded; s: SondeInfo; now: number; t: Dict }) {
  const sensors = sondeSensors(s, t);
  const seconds = Math.max(0, Math.round((now - d.time) / 1000));
  return (
    <li className="aprs">
      <div className="aprs-line">
        <Icon name="balloon" />
        <b>{s.serial}</b>
        <span className="badge">{s.kind}</span>
        <span className="right muted small">
          {t.common.ago(seconds < 120 ? `${seconds} s` : `${Math.floor(seconds / 60)} min`)}
        </span>
      </div>
      <div className="aprs-detail ais">{sondeFlight(s, t)}</div>
      {sensors && <div className="aprs-detail ais">{sensors}</div>}
      <div className="aprs-path ais">
        {formatMHz(d.freq)} MHz · {t.planes.messages(s.messages)}
        {s.satellites != null && ` · ${t.sondes.satellites(s.satellites)}`}
        {s.battery_v != null && ` · ${num(s.battery_v, 1)} V`}
        {' · '}
        <a className="loc" href={`/map?call=${encodeURIComponent(s.serial)}`} target="rustysdr-map">
          {t.ais.viewOnMap}
        </a>
      </div>
    </li>
  );
}
