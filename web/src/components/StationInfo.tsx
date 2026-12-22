import { useStations, useStationText } from '../broadcasts';
import { useT } from '../i18n';
import { useApp } from '../store';
import { isDigital } from '../tuning';

/** Lejos de una emisora hasta tanto (Hz) se la sigue oyendo. */
const NEAR = 1000;
const MAX = 3;

/** Qué emisoras de onda corta transmiten en la frecuencia sintonizada. */
export function StationInfo() {
  const show = useApp((s) => s.showStations && !isDigital(s.mode) && s.mode !== 'wfm');
  const freq = useApp((s) => (s.rx ? s.rx.center_hz + s.tunedOffset : 0));
  const stations = useStations(show);
  const text = useStationText();
  const t = useT();
  const here = (stations ?? []).filter((s) => Math.abs(s.freq_hz - freq) <= NEAR);
  if (here.length === 0) return null;
  return (
    <div className="rds stations-here" role="group" aria-label={t.stations.label}>
      {here.slice(0, MAX).map((s, i) => (
        <div key={i}>
          <span className="rds-head">
            <strong>{s.station}</strong>
            <small>{text.languages(s)}</small>
          </span>
          <span className="rds-text">
            {[text.site(s.site), text.target(s), text.hours(s), s.irregular && t.stations.irregular]
              .filter(Boolean)
              .join(' · ')}
          </span>
        </div>
      ))}
      {here.length > MAX && <span className="rds-text">{t.stations.more(here.length - MAX)}</span>}
    </div>
  );
}
