import L from 'leaflet';
import type { MapStyle } from '../protocol';
import { provider } from './keys';
import { MAP_STYLES } from './styles';

/** El mapa de fondo, con la clave de su servicio si pide una.
 *  `onProblem` avisa si no llega ninguna imagen, y si después llegan. */
export function tiles(style: MapStyle = 'osm', key = '', onProblem?: (failed: boolean) => void): L.LayerGroup {
  const s = MAP_STYLES[style];
  const who = provider(style);
  const query = who ? `?${who === 'carto' ? 'key' : 'api_key'}=${encodeURIComponent(key)}` : '';
  const group = L.layerGroup();
  for (const [i, url] of s.urls.entries()) {
    const layer = L.tileLayer(url + query, { maxNativeZoom: s.zoom, maxZoom: 19, attribution: s.credit, zIndex: i });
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
