import L from 'leaflet';
import type { MapStyle } from '../protocol';
import { MAP_STYLES, isStadia } from './styles';

/** El mapa de fondo. `stadiaKey` solo hace falta si se entra por un nombre público.
 *  `onProblem` avisa si no llega ninguna imagen, y si después llegan. */
export function tiles(style: MapStyle = 'osm', stadiaKey = '', onProblem?: (failed: boolean) => void): L.LayerGroup {
  const s = MAP_STYLES[style];
  const key = isStadia(style) && stadiaKey ? `?api_key=${encodeURIComponent(stadiaKey)}` : '';
  const group = L.layerGroup();
  for (const [i, url] of s.urls.entries()) {
    const layer = L.tileLayer(url + key, { maxNativeZoom: s.zoom, maxZoom: 19, attribution: s.credit, zIndex: i });
    if (i === 0 && onProblem) {
      let arrived = false;
      layer.on('tileload', () => {
        if (!arrived) onProblem(false);
        arrived = true;
      });
      layer.on('tileerror', () => arrived || onProblem(true));
    }
    layer.addTo(group);
  }
  return group;
}
