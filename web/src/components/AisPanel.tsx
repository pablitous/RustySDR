import { useEffect, useMemo, useState } from 'react';
import { useApp } from '../store';
import type { Decoded } from '../protocol';
import { type Dict, useT } from '../i18n';
import { aisKind, aisMsgType, aisShipType, aisStatus } from '../aisText';
import { Icon } from './Icon';

const ago = (ms: number, now: number) => {
  const s = Math.max(0, Math.round((now - ms) / 1000));
  return s < 60 ? `${s} s` : s < 3600 ? `${Math.floor(s / 60)} min` : `${Math.floor(s / 3600)} h`;
};

interface Vessel {
  mmsi: number;
  last: Decoded;
  count: number;
}

/** Barcos recibidos por AIS (el último dato de cada uno), el más reciente arriba. */
export function AisPanel() {
  const t = useT();
  const decoded = useApp((s) => s.decoded);
  const set = useApp((s) => s.set);
  const [now, setNow] = useState(() => Date.now());
  const [onlyMoving, setOnlyMoving] = useState(false);
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 5000);
    return () => clearInterval(id);
  }, []);

  const all = useMemo(() => decoded.filter((d) => d.mode === 'ais' && d.ais), [decoded]);
  const vessels = useMemo(() => {
    const map = new Map<number, Vessel>();
    for (const d of all) {
      const v = map.get(d.ais!.mmsi);
      map.set(d.ais!.mmsi, { mmsi: d.ais!.mmsi, last: d, count: (v?.count ?? 0) + 1 });
    }
    return [...map.values()]
      .filter((v) => !onlyMoving || (v.last.ais!.speed_kn ?? 0) >= 0.5)
      .sort((a, b) => b.last.time - a.last.time);
  }, [all, onlyMoving]);

  return (
    <aside className="decoded" aria-label={t.ais.label}>
      <header className="decoded-head">
        <div>
          <strong>AIS</strong>
          <span className="muted"> · {t.ais.channels}</span>
          <div className="muted small">{t.ais.counts(vessels.length, all.length)}</div>
        </div>
        <div className="decoded-actions">
          <label className="check" title={t.ais.onlyMovingTitle}>
            <input type="checkbox" checked={onlyMoving} onChange={(e) => setOnlyMoving(e.target.checked)} />{' '}
            {t.ais.onlyMoving}
          </label>
          <button
            className="chip"
            onClick={() => set({ decoded: decoded.filter((d) => d.mode !== 'ais') })}
            disabled={!all.length}
          >
            {t.common.clear}
          </button>
          <a className="chip" href="/map" target="rustysdr-map" title={t.ais.mapTitle}>
            <Icon name="map" size={14} /> {t.common.map}
          </a>
        </div>
      </header>
      <div className="decoded-list">
        {vessels.length === 0 ? (
          <p className="muted empty">{t.ais.listening}</p>
        ) : (
          <ul className="aprs-list">
            {vessels.map((v) => (
              <VesselRow key={v.mmsi} v={v} now={now} t={t} />
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}

function VesselRow({ v, now, t }: { v: Vessel; now: number; t: Dict }) {
  const a = v.last.ais!;
  const d = v.last;
  const moving = (a.speed_kn ?? 0) >= 0.5;
  const icon = a.kind === 'base' || a.kind === 'unknown' ? 'antenna' : a.kind === 'aton' ? 'buoy' : moving ? 'ship' : 'anchor';
  const detail = [
    a.speed_kn != null && t.ais.knots(a.speed_kn.toFixed(1)),
    a.course != null && moving && t.ais.course(Math.round(a.course)),
    aisStatus(a.status, t),
    t.ais.last(aisMsgType(a.msg_type, t)),
  ].filter(Boolean);
  return (
    <li className="aprs" title={d.msg}>
      <div className="aprs-line">
        <Icon name={icon} />
        <b>{a.name ?? `MMSI ${a.mmsi}`}</b>
        {a.callsign && <span className="muted small">{a.callsign}</span>}
        <span className="badge">{aisShipType(a.ship_type, t) ?? aisKind(a.kind, t)}</span>
        <span className="right muted small">{t.common.ago(ago(d.time, now))}</span>
      </div>
      {detail.length > 0 && <div className="aprs-detail ais">{detail.join(' · ')}</div>}
      {a.destination && <div className="aprs-text ais">{t.ais.destination(a.destination)}</div>}
      <div className="aprs-path ais">
        {a.name ? `MMSI ${a.mmsi} · ` : ''}
        {t.ais.counts2(v.count, a.channel)}
        {d.lat === undefined && ` · ${t.ais.noPosition}`}
        {d.lat !== undefined && (
          <>
            {' · '}
            <a className="loc" href={`/map?call=${a.mmsi}`} target="rustysdr-map">
              {t.ais.viewOnMap}
            </a>
          </>
        )}
      </div>
    </li>
  );
}
