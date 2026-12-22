import { useMemo, useState } from 'react';
import { useApp } from '../store';
import { formatMHz } from '../format';
import { aprsSymbol } from '../aprsSymbols';
import type { Decoded } from '../protocol';
import { useT } from '../i18n';
import { Icon } from './Icon';

const utc = (ms: number) => new Date(ms).toISOString().slice(11, 19);

const FILTERS = ['all', 'position', 'message', 'weather', 'status'] as const;
type Filter = (typeof FILTERS)[number];

function matches(d: Decoded, f: Filter) {
  const k = d.aprs?.kind;
  switch (f) {
    case 'all':
      return true;
    case 'position':
      return d.lat !== undefined;
    case 'message':
      return k === 'message' || k === 'bulletin';
    case 'weather':
      return k === 'weather';
    case 'status':
      return k === 'status';
  }
}

/** Paquetes APRS recibidos, el más nuevo arriba. */
export function AprsPanel() {
  const decoded = useApp((s) => s.decoded);
  const rx = useApp((s) => s.rx);
  const tunedOffset = useApp((s) => s.tunedOffset);
  const set = useApp((s) => s.set);
  const t = useT();
  const [filter, setFilter] = useState<Filter>('all');
  const dial = rx ? rx.center_hz + tunedOffset : 0;

  const all = useMemo(() => decoded.filter((d) => d.mode === 'packet'), [decoded]);
  const rows = useMemo(() => all.filter((d) => matches(d, filter)).reverse(), [all, filter]);
  const stations = new Set(all.map((d) => d.callsign)).size;

  return (
    <aside className="decoded" aria-label={t.aprs.label}>
      <header className="decoded-head">
        <div>
          <strong>APRS</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
          <div className="muted small">{t.aprs.counts(all.length, stations)}</div>
        </div>
        <div className="decoded-actions">
          <select
            className="chip"
            value={filter}
            onChange={(e) => setFilter(e.target.value as Filter)}
            aria-label={t.aprs.filter}
          >
            {FILTERS.map((k) => (
              <option key={k} value={k}>
                {t.aprs.filters[k]}
              </option>
            ))}
          </select>
          <button
            className="chip"
            onClick={() => set({ decoded: decoded.filter((d) => d.mode !== 'packet') })}
            disabled={!all.length}
          >
            {t.common.clear}
          </button>
          <a className="chip" href="/map" target="rustysdr-map" title={t.aprs.mapTitle}>
            <Icon name="map" size={14} /> {t.common.map}
          </a>
        </div>
      </header>
      <div className="decoded-list">
        {rows.length === 0 ? (
          <p className="muted empty">{t.aprs.listening}</p>
        ) : (
          <ul className="aprs-list">
            {rows.map((d, i) => (
              <Packet key={`${d.time}-${i}-${d.msg}`} d={d} />
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}

function Packet({ d }: { d: Decoded }) {
  const t = useT();
  const a = d.aprs;
  const sym =
    d.symbol || !a
      ? aprsSymbol(d.symbol, t)
      : a.kind === 'message' || a.kind === 'bulletin'
        ? { icon: 'mail' as const, label: t.aprs.msgIcon }
        : a.kind === 'status'
          ? { icon: 'chat' as const, label: t.aprs.statusIcon }
          : { icon: 'box' as const, label: t.aprs.packetIcon };
  const parts: string[] = [];
  if (d.lat !== undefined && d.lon !== undefined) parts.push(`${d.lat.toFixed(4)}, ${d.lon.toFixed(4)}`);
  if (a?.speed_kmh) parts.push(`${Math.round(a.speed_kmh)} km/h`);
  if (a?.course) parts.push(`${a.course}°`);
  if (a?.altitude_m != null) parts.push(`${Math.round(a.altitude_m)} m`);
  const w = a?.weather;
  const wx = w
    ? [
        w.temp_c != null && `${w.temp_c} °C`,
        w.humidity != null && t.aprs.humidity(w.humidity),
        w.wind_kmh != null && t.aprs.wind(`${Math.round(w.wind_kmh)} km/h${w.wind_dir != null ? ` ${w.wind_dir}°` : ''}`),
        w.gust_kmh != null && t.aprs.gusts(Math.round(w.gust_kmh)),
        w.pressure_hpa != null && `${w.pressure_hpa} hPa`,
        w.rain_1h_mm ? t.aprs.rain(w.rain_1h_mm.toFixed(1)) : false,
      ].filter(Boolean)
    : [];
  const viaObject = a && d.callsign !== a.source;
  const mapHref = d.callsign ? `/map?call=${encodeURIComponent(d.callsign)}` : '/map';
  return (
    <li className="aprs" title={d.msg}>
      <div className="aprs-line">
        <span className="num muted">{utc(d.time)}</span>
        <span className="aprs-icon" title={sym.label}>
          <Icon name={sym.icon} />
        </span>
        <b>{d.callsign}</b>
        {viaObject && <span className="muted small">{t.aprs.from(a.source)}</span>}
        <span className="badge">{t.aprs.kinds[a?.kind ?? 'other'] ?? a?.kind}</span>
        {d.lat !== undefined && (
          <a className="loc right" href={mapHref} target="rustysdr-map" title={t.common.viewOnMap}>
            {t.aprs.mapLink}
          </a>
        )}
      </div>
      {(a?.kind === 'message' || a?.kind === 'bulletin') && (
        <div className="aprs-text">
          → <b>{d.callee}</b>: {a.comment}
        </div>
      )}
      {parts.length > 0 && <div className="aprs-detail">{parts.join(' · ')}</div>}
      {wx.length > 0 && <div className="aprs-detail">{wx.join(' · ')}</div>}
      {a && a.kind !== 'message' && a.kind !== 'bulletin' && a.comment && <div className="aprs-text">{a.comment}</div>}
      {a && a.path.length > 0 && <div className="aprs-path">{t.aprs.via(a.path.join(', '))}</div>}
    </li>
  );
}
