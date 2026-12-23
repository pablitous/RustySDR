// Los mapas de fondo. Sin Leaflet, que la configuración no lo necesita para mostrar la lista.
import type { MapStyle } from '../protocol';

interface Style {
  /** El nombre es el del servicio: no se traduce. */
  label: string;
  urls: string[];
  /** Hasta qué zoom tiene imágenes propias; más cerca, se agrandan. */
  zoom: number;
  credit: string;
  /** Fondo oscuro: lo que se dibuja encima va en claro. */
  dark?: boolean;
}

const OSM = '&copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a>';
const CARTO = `${OSM} &copy; <a href="https://carto.com/attributions">CARTO</a>`;
const STADIA = `&copy; <a href="https://stadiamaps.com/">Stadia Maps</a> &copy; <a href="https://openmaptiles.org/">OpenMapTiles</a> ${OSM}`;
const esri = (name: string) => `https://server.arcgisonline.com/ArcGIS/rest/services/${name}/MapServer/tile/{z}/{y}/{x}`;
const carto = (name: string) => `https://{s}.basemaps.cartocdn.com/${name}/{z}/{x}/{y}{r}.png`;
const stadia = (name: string) => `https://tiles.stadiamaps.com/tiles/${name}/{z}/{x}/{y}{r}.png`;

export const MAP_STYLES: Record<MapStyle, Style> = {
  osm: { label: 'OpenStreetMap', urls: ['https://tile.openstreetmap.org/{z}/{x}/{y}.png'], zoom: 19, credit: OSM },
  opentopo: {
    label: 'OpenTopoMap',
    urls: ['https://{s}.tile.opentopomap.org/{z}/{x}/{y}.png'],
    zoom: 17,
    credit: `${OSM}, <a href="http://viewfinderpanoramas.org">SRTM</a> | &copy; <a href="https://opentopomap.org">OpenTopoMap</a> (<a href="https://creativecommons.org/licenses/by-sa/3.0/">CC-BY-SA</a>)`,
  },
  'esri-topo': {
    label: 'Esri WorldTopo',
    urls: [esri('World_Topo_Map')],
    zoom: 19,
    credit: 'Tiles &copy; Esri, DeLorme, NAVTEQ, TomTom, USGS, FAO, NPS, GeoBase, IGN, METI',
  },
  'esri-street': {
    label: 'Esri WorldStreet',
    urls: [esri('World_Street_Map')],
    zoom: 19,
    credit: 'Tiles &copy; Esri, DeLorme, NAVTEQ, USGS, METI, TomTom',
  },
  'esri-imagery': {
    label: 'Esri WorldImagery',
    urls: [esri('World_Imagery')],
    zoom: 18,
    credit: 'Tiles &copy; Esri, i-cubed, USDA, USGS, AEX, GeoEye, Getmapping, Aerogrid, IGN, IGP, UPR-EGP',
    dark: true,
  },
  'esri-natgeo': {
    label: 'Esri NatGeoWorld',
    urls: [esri('NatGeo_World_Map')],
    zoom: 16,
    credit: 'Tiles &copy; Esri, National Geographic, DeLorme, NAVTEQ, UNEP-WCMC, USGS, NASA, ESA, METI, NOAA',
  },
  'esri-gray': {
    label: 'Esri WorldGray',
    // Los nombres de los lugares vienen aparte.
    urls: [esri('Canvas/World_Light_Gray_Base'), esri('Canvas/World_Light_Gray_Reference')],
    zoom: 16,
    credit: 'Tiles &copy; Esri, DeLorme, NAVTEQ',
  },
  'carto-positron': { label: 'CartoDB Positron', urls: [carto('light_all')], zoom: 20, credit: CARTO },
  'carto-dark': { label: 'CartoDB DarkMatter', urls: [carto('dark_all')], zoom: 20, credit: CARTO, dark: true },
  'carto-voyager': { label: 'CartoDB Voyager', urls: [carto('rastertiles/voyager')], zoom: 20, credit: CARTO },
  'stadia-alidade': { label: 'Stadia Alidade', urls: [stadia('alidade_smooth')], zoom: 20, credit: STADIA },
  'stadia-dark': { label: 'Stadia AlidadeDark', urls: [stadia('alidade_smooth_dark')], zoom: 20, credit: STADIA, dark: true },
};
export const MAP_STYLE_NAMES = Object.keys(MAP_STYLES) as MapStyle[];

export const isStadia = (style: MapStyle) => style.startsWith('stadia-');

