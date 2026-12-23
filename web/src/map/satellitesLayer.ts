// Capa del mapa con los satélites: dónde están, desde dónde se los ve y por dónde van a pasar.
import L from 'leaflet';
import type { Dict } from '../i18n';
import { glyph } from '../glyphs';
import type { SatelliteNow } from '../satellites';

const EARTH_KM = 6371;
const COLOR = '#facc15';

/** Hasta dónde se lo ve sobre el horizonte (km sobre la superficie). */
const reach = (alt: number) => EARTH_KM * Math.acos(EARTH_KM / (EARTH_KM + alt));

/** El borde de esa zona. Cerca de los polos no es un círculo en el mapa: se calcula punto por punto. */
function outline(lat: number, lon: number, alt: number): [number, number][] {
  const rad = Math.PI / 180;
  const d = reach(alt) / EARTH_KM;
  const [s, c] = [Math.sin(lat * rad), Math.cos(lat * rad)];
  return Array.from({ length: 73 }, (_, i) => {
    const b = i * 5 * rad;
    const y = Math.asin(s * Math.cos(d) + c * Math.sin(d) * Math.cos(b));
    const x = Math.atan2(Math.sin(b) * Math.sin(d) * c, Math.cos(d) - s * Math.sin(y));
    return [y / rad, lon + x / rad];
  });
}

/** Parte la línea donde da la vuelta al mapa. */
function pieces(line: [number, number][]): [number, number][][] {
  const out: [number, number][][] = [[]];
  line.forEach((p, i) => {
    if (i && Math.abs(p[1] - line[i - 1][1]) > 180) out.push([]);
    out.at(-1)!.push(p);
  });
  return out;
}

export function drawSatellites(layer: L.LayerGroup, satellites: SatelliteNow[], t: Dict) {
  layer.clearLayers();
  for (const s of satellites) {
    if (!s.place) continue;
    const { lat, lon, alt_km } = s.place;
    const line = { color: COLOR, interactive: false };
    if (s.track) L.polyline(pieces(s.track), { ...line, weight: 1.5, opacity: 0.55 }).addTo(layer);
    L.polyline(pieces(outline(lat, lon, alt_km)), { ...line, weight: 1.5, opacity: 0.8, dashArray: '4 5' }).addTo(layer);
    const name = document.createElement('span');
    const state =
      s.elevation !== null && s.azimuth !== null && s.elevation > 0
        ? t.satellites.visible(Math.round(s.elevation), t.satellites.toward(s.azimuth))
        : t.satellites.below;
    name.textContent = `${s.name} · ${s.receiving ? t.satellites.receiving : state}`;
    L.marker([lat, lon], {
      icon: L.divIcon({ className: 'satellite-marker', html: glyph('satellite', 22), iconSize: [30, 30] }),
      zIndexOffset: 1000,
    })
      .bindTooltip(name, { permanent: true, direction: 'right', offset: [14, 0], className: 'satellite-name' })
      .addTo(layer);
  }
}
