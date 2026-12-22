import { useEffect, useMemo, useState } from 'react';
import { useApp } from '../store';
import type { AircraftInfo, Decoded } from '../protocol';
import { type Dict, useT } from '../i18n';
import { MODE_LABELS } from '../tuning';
import { Icon } from './Icon';

/** Sin noticias durante este tiempo, el avión sale de la lista (ms). */
const FORGET = 5 * 60_000;

/** Códigos del transpondedor que avisan de una emergencia. */
const ALERTS = ['7500', '7600', '7700'];

/** Aviones recibidos por ADS-B o UAT, por vuelo. */
export function PlanePanel() {
  const t = useT();
  const mode = useApp((s) => s.mode);
  const decoded = useApp((s) => s.decoded);
  const problem = useApp((s) => (s.decoder.mode === s.mode ? s.decoder.problem : null));
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, []);

  const planes = useMemo(() => {
    const name = (d: Decoded) => d.adsb!.flight ?? `~${d.adsb!.icao}`;
    return decoded
      .filter((d) => d.mode === mode && d.adsb && now - d.time < FORGET)
      .sort((a, b) => name(a).localeCompare(name(b)));
  }, [decoded, mode, now]);
  const placed = planes.filter((d) => d.lat !== undefined).length;

  return (
    <aside className="decoded" aria-label={t.planes.label}>
      <header className="decoded-head">
        <div>
          <strong>{MODE_LABELS[mode]}</strong>
          <span className="muted"> · {mode === 'uat' ? 978 : 1090} MHz</span>
          <div className="muted small">{t.planes.counts(planes.length, placed)}</div>
        </div>
        <div className="decoded-actions">
          <a className="chip" href="/map" target="rustysdr-map" title={t.planes.mapTitle}>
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
        {planes.length === 0 ? (
          !problem && <p className="muted empty">{t.planes.listening(mode === 'uat' ? 978 : 1090)}</p>
        ) : (
          <ul className="aprs-list">
            {planes.map((d) => (
              <Plane key={d.callsign} d={d} a={d.adsb!} now={now} t={t} />
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}

function Plane({ d, a, now, t }: { d: Decoded; a: AircraftInfo; now: number; t: Dict }) {
  const alert = a.squawk && ALERTS.includes(a.squawk);
  const climb = a.climb_fpm ?? 0;
  const detail = [
    a.on_ground ? t.planes.ground : a.altitude_ft != null && `${a.altitude_ft.toLocaleString()} ft${climb > 200 ? ' ↑' : climb < -200 ? ' ↓' : ''}`,
    a.speed_kn != null && t.ais.knots(String(Math.round(a.speed_kn))),
    a.course != null && t.ais.course(Math.round(a.course)),
  ].filter(Boolean);
  return (
    <li className="aprs">
      <div className="aprs-line">
        <Icon name={a.category === 'A7' ? 'helicopter' : 'plane'} />
        <b>{a.flight ?? a.icao}</b>
        {a.squawk && (
          <span className={`badge ${alert ? 'alert' : ''}`} title={t.planes.squawkTitle}>
            {alert ? `${a.squawk} ${t.planes.alerts[a.squawk]}` : a.squawk}
          </span>
        )}
        <span className="right muted small">{t.common.ago(`${Math.max(0, Math.round((now - d.time) / 1000))} s`)}</span>
      </div>
      {detail.length > 0 && <div className="aprs-detail ais">{detail.join(' · ')}</div>}
      <div className="aprs-path ais">
        ICAO {a.icao} · {t.planes.messages(a.messages)}
        {d.db != null && ` · ${d.db.toFixed(0)} dBFS`}
        {' · '}
        {d.lat === undefined ? (
          t.ais.noPosition
        ) : (
          <a className="loc" href={`/map?call=${a.icao}`} target="rustysdr-map">
            {t.ais.viewOnMap}
          </a>
        )}
      </div>
    </li>
  );
}
