import { useEffect, useMemo, useState } from 'react';
import { formatMHz } from '../format';
import { type Dict, useT } from '../i18n';
import type { Decoded } from '../protocol';
import { useApp } from '../store';

const ago = (ms: number, now: number) => {
  const s = Math.max(0, Math.round((now - ms) / 1000));
  return s < 60 ? `${s} s` : s < 3600 ? `${Math.floor(s / 60)} min` : `${Math.floor(s / 3600)} h`;
};

/** Unidades, según cómo termina el nombre que les da rtl_433. */
const UNITS: [string, string][] = [
  ['_C', ' °C'],
  ['_km_h', ' km/h'],
  ['_m_s', ' m/s'],
  ['_mm_h', ' mm/h'],
  ['_mm', ' mm'],
  ['_hPa', ' hPa'],
  ['_kPa', ' kPa'],
  ['_dir_deg', '°'],
  ['_lux', ' lux'],
  ['_kWh', ' kWh'],
  ['_W', ' W'],
  ['_V', ' V'],
  ['_A', ' A'],
];

/** Un dato para leer: los conocidos con su nombre, los demás como los manda el programa. */
function field(key: string, value: unknown, t: Dict): string | null {
  if (key === 'model' || key === 'id' || key === 'channel' || value === null) return null;
  if (key === 'battery_ok') return Number(value) >= 0.3 ? null : `🪫 ${t.sensors.lowBattery}`;
  const [suffix, unit] = UNITS.find(([s]) => key.endsWith(s)) ?? ['', key === 'humidity' || key === 'moisture' ? ' %' : ''];
  const base = suffix ? key.slice(0, -suffix.length) : key;
  const name = t.sensors.fields[suffix === '_dir_deg' ? `${base}_dir` : base] ?? base.replaceAll('_', ' ');
  const text =
    typeof value === 'number' ? String(Math.round(value * 100) / 100) : typeof value === 'object' ? JSON.stringify(value) : String(value);
  return `${name} ${text}${unit}`;
}

/** Sensores (ISM): lo último que mandó cada uno, el más reciente arriba. */
export function SensorPanel() {
  const t = useT();
  const decoded = useApp((s) => s.decoded);
  const problem = useApp((s) => (s.decoder.mode === 'ism' ? s.decoder.problem : null));
  const dial = useApp((s) => (s.rx ? s.rx.center_hz + s.tunedOffset : 0));
  const set = useApp((s) => s.set);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 5000);
    return () => clearInterval(id);
  }, []);

  const all = useMemo(() => decoded.filter((d) => d.mode === 'ism'), [decoded]);
  const sensors = useMemo(() => {
    const map = new Map<string, { last: Decoded; count: number }>();
    for (const d of all) {
      const key = d.callsign ?? '';
      map.set(key, { last: d, count: (map.get(key)?.count ?? 0) + 1 });
    }
    return [...map.entries()].sort((a, b) => b[1].last.time - a[1].last.time);
  }, [all]);

  return (
    <aside className="decoded" aria-label={t.sensors.label}>
      <header className="decoded-head">
        <div>
          <strong>ISM</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
          <div className="muted small">{t.sensors.counts(sensors.length, all.length)}</div>
        </div>
        <div className="decoded-actions">
          <button
            className="chip"
            onClick={() => set({ decoded: decoded.filter((d) => d.mode !== 'ism') })}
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
        {sensors.length === 0 ? (
          !problem && <p className="muted empty">{t.sensors.listening}</p>
        ) : (
          <ul className="aprs-list">
            {sensors.map(([name, { last, count }]) => (
              <li key={name} className="aprs">
                <div className="aprs-line">
                  <span className="aprs-icon">📟</span>
                  <b>{name}</b>
                  <span className="right muted small">{t.common.ago(ago(last.time, now))}</span>
                </div>
                <div className="aprs-text ais">
                  {Object.entries(last.ism ?? {})
                    .map(([k, v]) => field(k, v, t))
                    .filter(Boolean)
                    .join(' · ')}
                </div>
                <div className="aprs-path ais">
                  {formatMHz(last.freq)} MHz · {t.sensors.received(count)}
                  {last.db != null && ` · ${last.db} dB`}
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}
