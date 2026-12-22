// Ubicación del receptor: se marca en el mapa, se busca una dirección o se escriben las coordenadas.
import { useEffect, useRef, useState } from 'react';
import L from 'leaflet';
import 'leaflet/dist/leaflet.css';
import { useT } from '../i18n';
import { toLocator } from '../locator';
import { tiles } from '../map/tiles';
import type { Location } from '../protocol';
import { Field, NumberInput } from './fields';
import { altitudeAt, findAddress, placeAt, type Found } from './geocode';

/** Cinco decimales: un metro. */
const round = (v: number) => Math.round(v * 1e5) / 1e5;

export default function LocationPicker({
  value,
  geocoder,
  onChange,
}: {
  value: Location | null;
  geocoder: string;
  /** Recibe lo que haya en ese momento: las respuestas de afuera llegan después de otros cambios. */
  onChange: (fn: (l: Location | null) => Location | null) => void;
}) {
  const t = useT();
  const g = t.general;
  const el = useRef<HTMLDivElement>(null);
  const map = useRef<L.Map | null>(null);
  const pin = useRef<L.CircleMarker | null>(null);
  const [text, setText] = useState('');
  const [found, setFound] = useState<Found[] | null>(null);
  const [busy, setBusy] = useState<'search' | 'details' | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  /** El último punto elegido: las respuestas de uno anterior no valen. */
  const turn = useRef(0);

  /** Averigua la ciudad (si no se sabe) y la altura de un punto. */
  const complete = async (lat: number, lon: number, known?: string) => {
    const id = ++turn.current;
    setBusy('details');
    setProblem(null);
    const [place, altitude] = await Promise.allSettled([
      known || !geocoder ? Promise.resolve(known ?? '') : placeAt(geocoder, lat, lon),
      altitudeAt(lat, lon),
    ]);
    if (id !== turn.current) return;
    setBusy(null);
    onChange(
      (l) =>
        l && {
          ...l,
          place: (place.status === 'fulfilled' && place.value) || l.place,
          altitude_m: altitude.status === 'fulfilled' ? (altitude.value ?? l.altitude_m) : l.altitude_m,
        },
    );
    if (place.status === 'rejected' || altitude.status === 'rejected') setProblem(g.locationFailed);
  };

  /** Otro punto: la ciudad y la altura de antes ya no valen. */
  const choose = (lat: number, lon: number, known?: string) => {
    const at = { lat: round(lat), lon: round(lon) };
    onChange(() => ({ ...at, place: known ?? '', altitude_m: null }));
    void complete(at.lat, at.lon, known);
  };
  const click = useRef(choose);
  click.current = choose;

  useEffect(() => {
    const m = L.map(el.current!, { worldCopyJump: true });
    if (value) m.setView([value.lat, value.lon], 12);
    else m.setView([-20, -40], 2);
    tiles().addTo(m);
    m.on('click', (e) => {
      const p = e.latlng.wrap();
      click.current(p.lat, p.lng);
    });
    map.current = m;
    return () => {
      turn.current++;
      m.remove();
      map.current = pin.current = null;
    };
    // Solo al abrir: después el mapa sigue al punto.
  }, []);

  const lat = value?.lat;
  const lon = value?.lon;
  const placed = lat !== undefined && lon !== undefined && Math.abs(lat) <= 90 && Math.abs(lon) <= 180;
  useEffect(() => {
    const m = map.current;
    if (!m) return;
    if (!placed) {
      pin.current?.remove();
      pin.current = null;
      return;
    }
    if (!pin.current)
      pin.current = L.circleMarker([lat, lon], { radius: 8, color: '#facc15', weight: 3, fillColor: '#0b0f14', fillOpacity: 1 }).addTo(m);
    pin.current.setLatLng([lat, lon]);
    if (!m.getBounds().contains([lat, lon])) m.setView([lat, lon], Math.max(m.getZoom(), 12));
  }, [placed, lat, lon]);

  const search = async () => {
    if (!text.trim() || busy === 'search') return;
    setBusy('search');
    setProblem(null);
    setFound(null);
    try {
      setFound(await findAddress(geocoder, text.trim()));
    } catch {
      setProblem(g.searchFailed);
    }
    setBusy(null);
  };

  return (
    <div className="location">
      {geocoder && (
        <div className="location-search">
          <Field label={g.address} hint={g.addressHint}>
            <input
              type="search"
              value={text}
              placeholder={g.addressExample}
              onChange={(e) => setText(e.target.value)}
              onKeyDown={(e) => {
                if (e.key !== 'Enter') return;
                e.preventDefault();
                void search();
              }}
            />
          </Field>
          <button type="button" className="chip" disabled={!text.trim() || busy === 'search'} onClick={() => void search()}>
            {busy === 'search' ? g.searching : g.search}
          </button>
        </div>
      )}
      {found && (
        <ul className="location-found" aria-label={g.address}>
          {found.length === 0 && <li className="hint">{g.nothingFound}</li>}
          {found.map((f, i) => (
            <li key={i}>
              <button
                type="button"
                onClick={() => {
                  setFound(null);
                  map.current?.setView([f.lat, f.lon], 15);
                  choose(f.lat, f.lon, f.place);
                }}
              >
                {f.name}
              </button>
            </li>
          ))}
        </ul>
      )}
      <div ref={el} className="location-map" role="application" aria-label={g.mapLabel} />
      <p className="hint">{value ? g.mapHint : g.mapEmpty}</p>
      {problem && (
        <p className="hint bad" role="alert">
          {problem}
        </p>
      )}
      {value && (
        <>
          <div className="row">
            <Field label={g.place} hint={busy === 'details' ? g.completing : g.placeHint}>
              <input value={value.place ?? ''} onChange={(e) => onChange((l) => l && { ...l, place: e.target.value })} />
            </Field>
            <Field label={g.altitude} hint={g.altitudeHint}>
              <NumberInput
                value={value.altitude_m ?? NaN}
                step={1}
                min={-500}
                max={9000}
                onChange={(v) => onChange((l) => l && { ...l, altitude_m: Number.isNaN(v) ? null : v })}
              />
            </Field>
          </div>
          <div className="row">
            <Field label={g.latitude} hint={g.latitudeHint}>
              <NumberInput
                value={value.lat}
                step={0.0001}
                min={-90}
                max={90}
                onChange={(v) => onChange((l) => l && { ...l, lat: Number.isNaN(v) ? 0 : v })}
              />
            </Field>
            <Field label={g.longitude} hint={g.longitudeHint}>
              <NumberInput
                value={value.lon}
                step={0.0001}
                min={-180}
                max={180}
                onChange={(v) => onChange((l) => l && { ...l, lon: Number.isNaN(v) ? 0 : v })}
              />
            </Field>
          </div>
          <div className="location-grid">
            <span>
              {g.grid} <strong>{placed ? toLocator(value.lat, value.lon) : '—'}</strong>
            </span>
            <button
              type="button"
              className="chip"
              disabled={!placed || busy === 'details'}
              onClick={() => void complete(value.lat, value.lon)}
            >
              {g.complete}
            </button>
          </div>
        </>
      )}
      <p className="hint">
        {g.altitudeSource}{' '}
        <a href="https://open-meteo.com/en/docs/elevation-api" target="_blank" rel="noreferrer">
          Open-Meteo
        </a>{' '}
        (Copernicus DEM).
      </p>
    </div>
  );
}
