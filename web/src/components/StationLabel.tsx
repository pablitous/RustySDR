import { locale, useT } from '../i18n';
import { toLocator } from '../locator';
import type { Station } from '../protocol';
import { useApp } from '../store';

/** Licencia y apodo; ciudad, cuadro y altura. */
export function stationText(s: Station | null) {
  const at = s?.location;
  const altitude = at?.altitude_m;
  return {
    owner: [s?.callsign, s?.nickname].filter(Boolean).join(' · '),
    place: at?.place ?? '',
    grid: at
      ? [toLocator(at.lat, at.lon), altitude != null && `${Math.round(altitude).toLocaleString(locale())} m`].filter(Boolean).join(' · ')
      : '',
  };
}

/** De quién es el receptor y dónde está, en dos renglones, con enlace al mapa. */
export function StationLabel() {
  const t = useT();
  const station = useApp((s) => s.station);
  const { owner, place, grid } = stationText(station);
  const all = [owner, grid, place].filter(Boolean).join(' · ');
  if (!all) return null;
  const body = (
    <>
      {(owner || grid) && (
        <span>
          {owner && <strong>{owner}</strong>}
          {owner && grid && ' · '}
          {grid}
        </span>
      )}
      {place && <span>{place}</span>}
    </>
  );
  if (!grid) return <span className="station-label">{body}</span>;
  return (
    <a className="station-label" href="/map" target="rustysdr-map" title={`${all}. ${t.top.stationTitle}`}>
      {body}
    </a>
  );
}
