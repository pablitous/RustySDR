// Capa del mapa con las plantas de onda corta que están transmitiendo.
import L from 'leaflet';
import type { Station, useStationText } from '../broadcasts';
import type { Dict } from '../i18n';
import { formatMHz } from '../format';
import type { ModeName } from '../protocol';

export function drawStations(
  layer: L.LayerGroup,
  stations: Station[],
  text: ReturnType<typeof useStationText>,
  t: Dict,
  distance: (at: { lat: number; lon: number }) => string,
  tune: (freq: number, mode: ModeName) => void,
) {
  layer.clearLayers();
  // Las plantas de un mismo lugar van en un solo marcador.
  const places = new Map<string, Station[]>();
  for (const s of stations) {
    if (s.site.lat === null || s.site.lon === null) continue;
    const key = `${s.site.lat},${s.site.lon}`;
    const list = places.get(key);
    if (list) list.push(s);
    else places.set(key, [s]);
  }
  for (const list of places.values()) {
    const { site } = list[0];
    const at = { lat: site.lat!, lon: site.lon! };
    const marker = L.marker([at.lat, at.lon], {
      icon: L.divIcon({ className: 'tower-marker', html: `<span>${list.length}</span>`, iconSize: [22, 22] }),
      title: `${text.site(site)}: ${t.stations.count(list.length)}`,
    });
    // Se arma recién al abrirlo: son muchas.
    marker.bindPopup(() => {
      const box = document.createElement('div');
      box.className = 'spot-popup tower-popup';
      const head = document.createElement('strong');
      head.textContent = text.site(site);
      const far = document.createElement('span');
      far.className = 'muted';
      far.textContent = distance(at);
      const ul = document.createElement('ul');
      for (const s of list) {
        const li = document.createElement('li');
        const button = document.createElement('button');
        button.textContent = `${formatMHz(s.freq_hz)} MHz`;
        button.title = t.stations.tune;
        button.onclick = () => tune(s.freq_hz, s.mode);
        const name = document.createElement('b');
        name.textContent = s.station;
        const more = document.createElement('div');
        more.className = 'muted';
        more.textContent = [
          text.languages(s),
          text.target(s),
          text.hours(s),
          s.irregular && t.stations.irregular,
        ]
          .filter(Boolean)
          .join(' · ');
        li.append(button, ' ', name, more);
        ul.append(li);
      }
      box.append(head, far, ul);
      return box;
    });
    marker.addTo(layer);
  }
}
