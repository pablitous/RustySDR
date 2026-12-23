// Mapa de estaciones decodificadas, como el de OpenWebRX: FT8, WSPR y demás por el cuadro de su
// locator; APRS, barcos y aviones en su posición, con su símbolo.
import { useEffect, useMemo, useRef, useState } from 'react';
import L from 'leaflet';
import 'leaflet/dist/leaflet.css';
import './map.css';
import type { MapStyle, SpotMode, Spot, Station } from '../protocol';
import { bandLabel } from '../format';
import { MODE_LABELS } from '../tuning';
import { aprsSymbol } from '../aprsSymbols';
import { Icon as Glyph } from '../components/Icon';
import { glyph } from '../glyphs';
import { type Dict, useT } from '../i18n';
import { aisKind, aisShipType, aisStatus } from '../aisText';
import { ICON_KINDS, iconKind, kindIcon, spotIcon } from './icons';
import { useBroadcasts, useStations, useStationText } from '../broadcasts';
import { tuneElsewhere } from '../tuneLink';
import { stationText } from '../components/StationLabel';
import { provider, usable, useKeys } from './keys';
import { ModesFilter } from './ModesFilter';
import { MAP_STYLE_NAMES, MAP_STYLES } from './styles';
import { tiles } from './tiles';
import { GridLayer } from './gridLayer';
import { drawStations } from './stationsLayer';
import { drawSatellites } from './satellitesLayer';
import { useSky } from '../satellites';
import { LORA_NETS, loraDetail } from '../loraText';
import { sondeFlight, sondeSensors } from '../sondeText';
import { ListenLock } from '../components/ListenLock';
import { LangSelect } from '../components/LangSelect';

interface Init {
  type: 'map_init';
  name: string;
  station: Station;
  hours: number;
  map_style: MapStyle;
  carto_key: string;
  stadia_key: string;
  spots: Spot[];
}

/** Lo que decodifica un receptor sin oyentes. */
interface Background {
  profile: string;
  modes: string[];
}

/** Cuánto queda un avión en el mapa (ms). */
const PLANE_KEEP = 10 * 60_000;
const MODES: SpotMode[] = [
  'ft8',
  'ft4',
  'wspr',
  'js8',
  'jt65',
  'jt9',
  'q65',
  'fst4',
  'fst4w',
  'msk144',
  'packet',
  'ais',
  'adsb',
  'uat',
  'vdl2',
  'hfdl',
  'sonde',
  'lora',
  'dsc',
  'dscvhf',
];
/** Los que tienen una posición exacta (o casi), y no un cuadro. */
/** En DSC también son barcos: la posición la manda quien llama o pide socorro. */
const isShip = (s: Spot) => s.mode === 'ais' || s.mode === 'dsc' || s.mode === 'dscvhf';
/** Aviones que mandan su posición todo el tiempo: se van del mapa enseguida. */
const listed = (s: Spot) => s.mode === 'adsb' || s.mode === 'uat';
/** Aviones, globos y estaciones de LoRa (las de APRS tienen su propio símbolo). */
const isPlane = (s: Spot) =>
  listed(s) || s.mode === 'vdl2' || s.mode === 'hfdl' || s.mode === 'sonde' || (s.mode === 'lora' && !s.symbol);
const MODE_COLORS: Record<SpotMode, string> = {
  ft8: '#38bdf8',
  ft4: '#a78bfa',
  wspr: '#f472b6',
  js8: '#fb7185',
  jt65: '#facc15',
  jt9: '#a3e635',
  q65: '#2dd4bf',
  fst4: '#818cf8',
  fst4w: '#e879f9',
  msk144: '#fb923c',
  packet: '#34d399',
  ais: '#f59e0b',
  adsb: '#60a5fa',
  uat: '#38bdf8',
  vdl2: '#22d3ee',
  hfdl: '#818cf8',
  sonde: '#f472b6',
  lora: '#c084fc',
  dsc: '#f87171',
  dscvhf: '#ef4444',
};
const BAND_ORDER = [
  '2200 m',
  '630 m',
  '160 m',
  '80 m',
  '60 m',
  '40 m',
  '30 m',
  '20 m',
  '17 m',
  '15 m',
  '12 m',
  '10 m',
  '6 m',
  '2 m',
  'VHF aérea',
  'VHF marina',
  '70 cm',
  '1090 MHz',
];
const BAND_COLORS = [
  '#94a3b8',
  '#64748b',
  '#ef4444',
  '#f97316',
  '#f59e0b',
  '#eab308',
  '#84cc16',
  '#22c55e',
  '#14b8a6',
  '#06b6d4',
  '#3b82f6',
  '#6366f1',
  '#a855f7',
  '#d946ef',
  '#22d3ee',
  '#0ea5e9',
  '#ec4899',
  '#60a5fa',
];
const PERIODS = [1, 3, 6, 12, 24, 72, 168];

const bandColor = (band: string | null) => {
  const i = band ? BAND_ORDER.indexOf(band) : -1;
  return i >= 0 ? BAND_COLORS[i] : '#94a3b8';
};

/** Cuadro del locator: 2°×1° para 4 caracteres, 5'×2,5' para 6. */
function squareBounds(loc: string): L.LatLngBoundsExpression | null {
  const u = loc.toUpperCase();
  if (!/^[A-R]{2}[0-9]{2}([A-X]{2})?$/.test(u)) return null;
  let lon = (u.charCodeAt(0) - 65) * 20 - 180 + Number(u[2]) * 2;
  let lat = (u.charCodeAt(1) - 65) * 10 - 90 + Number(u[3]);
  let w = 2;
  let h = 1;
  if (u.length === 6) {
    w = 2 / 24;
    h = 1 / 24;
    lon += (u.charCodeAt(4) - 65) * w;
    lat += (u.charCodeAt(5) - 65) * h;
  }
  return [
    [lat, lon],
    [lat + h, lon + w],
  ];
}

function distanceKm(a: { lat: number; lon: number }, b: { lat: number; lon: number }) {
  const r = Math.PI / 180;
  const dLat = (b.lat - a.lat) * r;
  const dLon = (b.lon - a.lon) * r;
  const x = Math.sin(dLat / 2) ** 2 + Math.cos(a.lat * r) * Math.cos(b.lat * r) * Math.sin(dLon / 2) ** 2;
  return 6371 * 2 * Math.asin(Math.sqrt(x));
}

function ago(ms: number, now: number, t: Dict) {
  const m = Math.round((now - ms) / 60_000);
  if (m < 1) return t.map.justNow;
  if (m < 60) return t.common.ago(`${m} min`);
  const h = Math.floor(m / 60);
  return t.common.ago(`${h} h ${m % 60 ? `${m % 60} min` : ''}`.trim());
}

/** Descripción de un barco en el idioma elegido (los spots viejos traen el texto armado). */
function shipText(s: Spot, t: Dict): string {
  if (!s.ais) return s.comment ?? '';
  return [
    aisShipType(s.ais.ship_type, t) ?? aisKind(s.ais.kind, t),
    aisStatus(s.ais.status, t),
    s.ais.destination && t.map.destination(s.ais.destination),
  ]
    .filter(Boolean)
    .join(' · ');
}

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/** Un dibujo de `icons.ts` (son textos propios, sin nada de lo recibido). */
const Icon = ({ html }: { html: string }) => <span className="map-icon" dangerouslySetInnerHTML={{ __html: html }} />;

/** El mapa de fondo que eligió esta persona, si eligió. */
function savedStyle(): MapStyle | null {
  const s = localStorage.getItem('rustysdr.map.style') as MapStyle | null;
  return s && s in MAP_STYLES ? s : null;
}

export function MapPage() {
  const el = useRef<HTMLDivElement>(null);
  const map = useRef<L.Map | null>(null);
  const layer = useRef<L.LayerGroup | null>(null);
  const towers = useRef<L.LayerGroup | null>(null);
  const home = useRef<L.Layer | null>(null);
  const focused = useRef(false);
  const [info, setInfo] = useState<Omit<Init, 'spots' | 'type'> | null>(null);
  const [spots, setSpots] = useState<Spot[]>([]);
  const [locked, setLocked] = useState(false);
  const [status, setStatus] = useState<'connecting' | 'open' | 'closed'>('connecting');
  const [modes, setModes] = useState<Set<SpotMode>>(new Set(MODES));
  const [band, setBand] = useState('');
  const [hours, setHours] = useState(24);
  const [colorBy, setColorBy] = useState<'mode' | 'band'>('band');
  const [now, setNow] = useState(() => Date.now());
  const [background, setBackground] = useState<Background[]>([]);
  const [showStations, setShowStations] = useState(() => localStorage.getItem('rustysdr.map.stations') === 'on');
  const [search, setSearch] = useState('');
  /** Cómo salió el pedido de sintonizar una emisora. */
  const [tuned, setTuned] = useState<{ ok: boolean; text: string } | null>(null);
  const stations = useStations(showStations);
  /** Si el receptor sigue satélites, y si se quieren ver. */
  const [hasSky, setHasSky] = useState(false);
  const [showSky, setShowSky] = useState(() => localStorage.getItem('rustysdr.map.satellites') !== 'off');
  const { sky } = useSky(hasSky && showSky && !locked);
  const skyLayer = useRef<L.LayerGroup | null>(null);
  const [chosenStyle, setChosenStyle] = useState(savedStyle);
  const keys = useKeys({ carto: info?.carto_key, stadia: info?.stadia_key });
  // El elegido; si pide una clave que falta o no sirve, el de este receptor, y si tampoco, el que anda siempre.
  // Mientras se comprueba la clave, ninguno.
  const checking = (s: MapStyle) => {
    const who = provider(s);
    return !!who && keys[who] === 'checking';
  };
  const wanted: MapStyle[] = info ? [...(chosenStyle ? [chosenStyle] : []), info.map_style, 'osm'] : [];
  const first = wanted.find((s) => usable(s, keys) || checking(s));
  const style = first && !checking(first) ? first : undefined;
  const [noTiles, setNoTiles] = useState(false);
  /** En el celular taparía medio mapa: empieza cerrada. */
  const [showLegend, setShowLegend] = useState(() => {
    const saved = localStorage.getItem('rustysdr.map.legend');
    return saved ? saved === 'on' : innerWidth > 760;
  });
  const [showGrid, setShowGrid] = useState(() => localStorage.getItem('rustysdr.map.grid') === 'on');
  const problem = useBroadcasts((s) => s.error);
  const text = useStationText();
  const t = useT();

  useEffect(() => {
    document.title = `${t.common.map} · RustySDR`;
  }, [t]);
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(id);
  }, []);

  useEffect(() => {
    let stopped = false;
    const poll = () =>
      fetch('/api/v2/status')
        .then((r) => r.json())
        .then((s: { background?: Record<string, Background | null>; satellites?: boolean }) => {
          if (stopped) return;
          setBackground(Object.values(s.background ?? {}).filter((b) => b !== null));
          setHasSky(s.satellites ?? false);
        })
        .catch(() => {});
    void poll();
    const id = setInterval(() => void poll(), 15_000);
    return () => {
      stopped = true;
      clearInterval(id);
    };
  }, []);

  // Conexión con reconexión automática.
  useEffect(() => {
    if (locked) return;
    let ws: WebSocket | null = null;
    let retry = 0;
    let stopped = false;
    const connect = () => {
      const proto = location.protocol === 'https:' ? 'wss' : 'ws';
      ws = new WebSocket(`${proto}://${location.host}/api/v2/map/ws`);
      setStatus('connecting');
      ws.onopen = () => {
        retry = 0;
        setStatus('open');
      };
      ws.onmessage = (ev) => {
        const m = JSON.parse(ev.data as string);
        if (m.type === 'map_init') {
          const { spots: list, type: _t, ...rest } = m as Init;
          setInfo(rest);
          setHours((h) => Math.min(h, rest.hours) || rest.hours);
          setSpots(list);
        } else if (m.type === 'locked') {
          // Se vuelve a conectar al poner la contraseña.
          stopped = true;
          setLocked(true);
        } else if (m.type === 'spot') {
          const s = m.spot as Spot;
          setSpots((prev) => [
            ...prev.filter((p) => !(p.callsign === s.callsign && p.mode === s.mode && p.band === s.band)),
            s,
          ]);
        }
      };
      ws.onclose = () => {
        setStatus('closed');
        if (!stopped) setTimeout(connect, Math.min(10_000, 500 * 2 ** retry++));
      };
    };
    connect();
    return () => {
      stopped = true;
      ws?.close();
    };
  }, [locked]);

  // Mapa de Leaflet (una sola vez).
  useEffect(() => {
    if (!el.current || map.current) return;
    const m = L.map(el.current, { worldCopyJump: true, zoomControl: true }).setView([-20, -60], 3);
    towers.current = L.layerGroup().addTo(m);
    layer.current = L.layerGroup().addTo(m);
    skyLayer.current = L.layerGroup().addTo(m);
    map.current = m;
    return () => {
      m.remove();
      map.current = null;
    };
  }, []);

  // El fondo. Hasta saber cuál es el de este receptor no se pide ninguno.
  const service = style && provider(style);
  const tileKey = (service && info?.[`${service}_key`]) || '';
  useEffect(() => {
    if (!map.current || !style) return;
    setNoTiles(false);
    const layer = tiles(style, tileKey, setNoTiles).addTo(map.current);
    return () => void layer.remove();
  }, [style, tileKey]);
  const dark = !!style && !!MAP_STYLES[style].dark;
  useEffect(() => {
    if (!map.current || !showGrid) return;
    const layer = new GridLayer(dark).addTo(map.current);
    return () => void layer.remove();
  }, [showGrid, dark]);

  useEffect(() => {
    if (skyLayer.current) drawSatellites(skyLayer.current, (hasSky && showSky && sky?.satellites) || [], t);
  }, [sky, hasSky, showSky, t]);

  // Marcador del receptor.
  useEffect(() => {
    const m = map.current;
    if (!m || !info?.station.location) return;
    home.current?.remove();
    const { lat, lon } = info.station.location;
    const about = stationText(info.station);
    home.current = L.circleMarker([lat, lon], {
      radius: 7,
      color: '#facc15',
      weight: 3,
      fillColor: '#0b0f14',
      fillOpacity: 1,
    })
      .bindTooltip([t.map.receiver(info.name), about.owner, about.place, about.grid].filter(Boolean).map(esc).join('<br>'))
      .addTo(m);
    const q = new URLSearchParams(location.search);
    if (!q.get('locator') && !q.get('call')) m.setView([lat, lon], 4);
  }, [info, t]);

  // Emisoras de onda corta: las que coinciden con lo que se busca.
  const found = useMemo(() => {
    const words = search.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return (stations ?? []).filter((s) => {
      if (words.length === 0) return true;
      const all = `${s.station} ${text.languages(s)} ${text.site(s.site)} ${text.target(s)}`.toLowerCase();
      // Un número es el comienzo de la frecuencia, en MHz o en kHz.
      const freq = (w: string) =>
        /^\d/.test(w) && [1e6, 1e3].some((unit) => String(s.freq_hz / unit).startsWith(w.replace(',', '.')));
      return words.every((w) => all.includes(w) || freq(w));
    });
    // `text` cambia en cada dibujo, pero depende solo del idioma.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stations, search, t]);
  useEffect(() => {
    if (!towers.current) return;
    const far = (at: { lat: number; lon: number }) =>
      info?.station.location ? ` · ${Math.round(distanceKm(info.station.location, at)).toLocaleString()} km` : '';
    drawStations(towers.current, found, text, t, far, (freq, mode) =>
      tuneElsewhere(freq, mode, (ok) =>
        setTuned({ ok, text: ok ? t.stations.tuned((freq / 1e6).toFixed(3)) : t.bookmarks.noProfile(freq / 1e6) }),
      ),
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [found, info, t]);
  useEffect(() => {
    if (!tuned) return;
    const id = setTimeout(() => setTuned(null), 5000);
    return () => clearTimeout(id);
  }, [tuned]);

  const bands = useMemo(
    () =>
      [...new Set(spots.map((s) => s.band).filter((b): b is string => !!b))].sort(
        (a, b) => BAND_ORDER.indexOf(a) - BAND_ORDER.indexOf(b),
      ),
    [spots],
  );

  const visible = useMemo(() => {
    const cutoff = now - hours * 3_600_000;
    const planes = Math.max(cutoff, now - PLANE_KEEP);
    return spots.filter((s) => s.time >= (listed(s) ? planes : cutoff) && modes.has(s.mode) && (!band || s.band === band));
  }, [spots, now, hours, modes, band]);

  // Cuadros por locator.
  useEffect(() => {
    const g = layer.current;
    if (!g) return;
    g.clearLayers();
    const params = new URLSearchParams(location.search);
    const wantCall = params.get('call')?.toUpperCase();
    // APRS: marcador en la posición exacta, con su símbolo.
    // AIS: la silueta del tipo de barco, girada según el rumbo (de costado si no se sabe).
    for (const s of visible.filter(isShip)) {
      const moving = (s.speed_kmh ?? 0) >= 1 && s.course != null;
      const label = s.name ?? s.callsign;
      const marker = L.marker([s.lat, s.lon], {
        icon: L.divIcon({
          className: 'ship-marker',
          html: `<span class="ship-shape">${spotIcon(s)}</span><span class="aprs-call">${esc(label)}</span>`,
          iconSize: [0, 0],
        }),
        opacity: Math.max(0.45, 1 - (now - s.time) / (hours * 3_600_000)),
      });
      const dist = info?.station.location ? ` · ${Math.round(distanceKm(info.station.location, s))} km` : '';
      const speed = s.speed_kmh != null ? t.ais.knots((s.speed_kmh / 1.852).toFixed(1)) : '';
      const course = moving ? ` · ${t.ais.course(Math.round(s.course!))}` : '';
      marker.bindPopup(
        `<div class="spot-popup"><strong>${spotIcon(s, 18)} ${esc(label)}</strong><span class="muted"> MMSI ${esc(s.callsign)}${dist}</span>` +
          (s.ais ? `<div>${esc(shipText(s, t))}</div><div>${esc(speed + course)}</div>` : '') +
          `<div class="muted">${MODE_LABELS[s.mode]} · ${esc(ago(s.time, now, t))}</div></div>`,
      );
      marker.addTo(g);
      if (wantCall && s.callsign === wantCall && !focused.current && map.current) {
        focused.current = true;
        map.current.setView([s.lat, s.lon], 12);
        marker.openPopup();
      }
    }
    // Aviones, globos y LoRa: la silueta de su clase, girada según el rumbo.
    for (const s of visible.filter(isPlane)) {
      const a = s.adsb;
      const label = s.name ?? s.callsign;
      const marker = L.marker([s.lat, s.lon], {
        icon: L.divIcon({
          className: 'ship-marker',
          html: `<span class="ship-shape">${spotIcon(s)}</span><span class="aprs-call">${esc(label)}</span>`,
          iconSize: [0, 0],
        }),
        opacity: Math.max(0.45, 1 - (now - s.time) / (listed(s) ? PLANE_KEEP : hours * 3_600_000)),
      });
      const dist = info?.station.location ? ` · ${Math.round(distanceKm(info.station.location, s))} km` : '';
      const detail = a
        ? [
            a.on_ground ? t.planes.ground : a.altitude_ft != null && `${a.altitude_ft.toLocaleString()} ft`,
            a.speed_kn != null && t.ais.knots(String(Math.round(a.speed_kn))),
            a.course != null && t.ais.course(Math.round(a.course)),
            a.squawk && `squawk ${a.squawk}`,
          ]
            .filter(Boolean)
            .join(' · ')
        : s.sonde
          ? [sondeFlight(s.sonde, t), sondeSensors(s.sonde, t)].filter(Boolean).join(' · ')
          : s.lora
            ? [s.lora.text, loraDetail(s.lora, t)].filter(Boolean).join(' · ')
            : s.msg;
      marker.bindPopup(
        `<div class="spot-popup"><strong>${spotIcon(s, 18)} ${esc(label)}</strong><span class="muted"> ${a ? `ICAO ${esc(s.callsign)}` : esc(s.sonde?.kind ?? (s.lora ? LORA_NETS[s.lora.net] : ''))}${dist}</span>` +
          `<div>${esc(detail)}</div>` +
          `<div class="muted">${MODE_LABELS[s.mode]} · ${esc(ago(s.time, now, t))}</div></div>`,
      );
      marker.addTo(g);
      if (wantCall && s.callsign.toUpperCase() === wantCall && !focused.current && map.current) {
        focused.current = true;
        map.current.setView([s.lat, s.lon], s.lora ? 12 : 9);
        marker.openPopup();
      }
    }
    for (const s of visible.filter((s) => s.symbol)) {
      const sym = aprsSymbol(s.symbol, t);
      const age = (now - s.time) / (hours * 3_600_000);
      const marker = L.marker([s.lat, s.lon], {
        icon: L.divIcon({
          className: 'aprs-marker',
          html: `<span class="aprs-glyph">${glyph(sym.icon)}</span><span class="aprs-call">${esc(s.callsign)}</span>`,
          iconSize: [0, 0],
        }),
        opacity: Math.max(0.45, 1 - age),
      });
      const dist = info?.station.location ? ` · ${Math.round(distanceKm(info.station.location, s))} km` : '';
      marker.bindPopup(
        `<div class="spot-popup"><strong>${glyph(sym.icon, 18)} ${esc(s.callsign)}</strong><span class="muted"> ${esc(sym.label)}${dist}</span>` +
          `<div>${esc(s.comment ?? '')}</div>` +
          `<div class="muted">${s.lora ? `${LORA_NETS[s.lora.net]} (LoRa)` : 'APRS'} · ${(s.freq / 1e6).toFixed(3)} MHz · ${esc(ago(s.time, now, t))} · ${esc(s.locator)}</div>` +
          `<div class="raw">${esc(s.msg)}</div></div>`,
      );
      marker.addTo(g);
      if (wantCall && s.callsign.toUpperCase() === wantCall && !focused.current && map.current) {
        focused.current = true;
        map.current.setView([s.lat, s.lon], 12);
        marker.openPopup();
      }
    }
    const bySquare = new Map<string, Spot[]>();
    for (const s of visible.filter((s) => !s.symbol && !isShip(s) && !isPlane(s))) {
      const k = s.locator.toUpperCase();
      bySquare.set(k, [...(bySquare.get(k) ?? []), s]);
    }
    const want = params.get('locator')?.toUpperCase();
    for (const [loc, list] of bySquare) {
      const bounds = squareBounds(loc);
      if (!bounds) continue;
      list.sort((a, b) => b.time - a.time);
      const newest = list[0];
      const age = (now - newest.time) / (hours * 3_600_000);
      const color = colorBy === 'mode' ? MODE_COLORS[newest.mode] : bandColor(newest.band);
      const rect = L.rectangle(bounds, {
        color,
        weight: 1,
        fillColor: color,
        fillOpacity: Math.max(0.15, 0.6 * (1 - age)),
      });
      const dist = info?.station.location ? ` · ${Math.round(distanceKm(info.station.location, newest))} km` : '';
      rect.bindTooltip(`${esc(loc)}: ${list.map((s) => esc(s.callsign)).join(', ')}`);
      rect.bindPopup(
        `<div class="spot-popup"><strong>${esc(loc)}</strong><span class="muted">${dist}</span><table>` +
          list
            .map(
              (s) =>
                `<tr><td><b>${esc(s.callsign)}</b></td><td>${MODE_LABELS[s.mode]}</td><td>${esc(bandLabel(s.band, t))}</td><td>${s.db != null ? `${s.db} dB` : ''}</td><td class="muted">${esc(ago(s.time, now, t))}</td></tr>` +
                `<tr class="msg"><td colspan="5">${esc(s.msg)} · ${(s.freq / 1e6).toFixed(6)} MHz</td></tr>`,
            )
            .join('') +
          '</table></div>',
      );
      rect.addTo(g);
      if (want && loc.startsWith(want) && !focused.current && map.current) {
        focused.current = true;
        map.current.fitBounds(bounds, { maxZoom: 7 });
        rect.openPopup();
      }
    }
  }, [visible, colorBy, now, hours, info, t]);

  // Los que tienen alguna estación: la lista entera es larga.
  const modesSeen = useMemo(() => {
    const seen = new Set(spots.map((s) => s.mode));
    return MODES.filter((m) => m === 'ft8' || seen.has(m));
  }, [spots]);

  // Las clases de barcos y aviones que hay en el mapa, para la referencia.
  const kinds = useMemo(() => {
    const seen = new Set(visible.filter((s) => s.mode === 'ais' || isPlane(s)).map(iconKind));
    return ICON_KINDS.filter((k) => seen.has(k));
  }, [visible]);

  // Qué quiere decir cada color.
  const colors: [string, string][] =
    colorBy === 'band'
      ? bands.map((b) => [bandColor(b), bandLabel(b, t)])
      : modesSeen.filter((m) => modes.has(m)).map((m) => [MODE_COLORS[m], MODE_LABELS[m]]);

  const recent = useMemo(
    () =>
      visible
        .slice()
        .sort((a, b) => b.time - a.time)
        .slice(0, 30),
    [visible],
  );
  const showModes = (list: SpotMode[], on: boolean) =>
    setModes((prev) => {
      const next = new Set(prev);
      for (const m of list) {
        if (on) next.add(m);
        else next.delete(m);
      }
      return next;
    });

  return (
    <div className="map-page">
      {locked && <ListenLock onDone={() => setLocked(false)} />}
      <header className="map-head">
        <a className="chip" href="/" title={t.settings.back}>
          <Glyph name="left" size={14} /> {t.map.receiverLink}
        </a>
        <strong>
          {t.common.map}
          {info ? ` · ${info.name}` : ''}
        </strong>
        <span className={`status status-${status}`}>
          {status === 'open'
            ? t.map.stations(visible.length)
            : status === 'connecting'
              ? t.top.connecting
              : t.top.disconnected}
        </span>
        <LangSelect />
      </header>
      <div className="map-body">
        <aside className="map-side">
          {background.length > 0 && (
            <section>
              <h3>{t.map.background}</h3>
              {background.map((b) => (
                <div key={b.profile}>
                  {b.profile}
                  <div className="muted">{b.modes.join(', ')}</div>
                </div>
              ))}
            </section>
          )}
          <section>
            <h3>{t.common.map}</h3>
            <select
              value={style ?? ''}
              aria-label={t.map.style}
              onChange={(e) => {
                const s = e.target.value as MapStyle;
                setChosenStyle(s);
                localStorage.setItem('rustysdr.map.style', s);
              }}
            >
              {!style && <option value="">…</option>}
              {MAP_STYLE_NAMES.filter((s) => usable(s, keys)).map((s) => (
                <option key={s} value={s}>
                  {MAP_STYLES[s].label}
                </option>
              ))}
            </select>
            {noTiles && style && (
              <p className="map-note bad" role="status">
                {t.map.noTiles}
              </p>
            )}
          </section>
          <section>
            <h3>{t.map.modes}</h3>
            <ModesFilter modes={modesSeen} chosen={modes} colors={MODE_COLORS} onChange={showModes} />
          </section>
          <section>
            <h3>{t.map.show}</h3>
            <label className="check">
              <input
                type="checkbox"
                checked={showGrid}
                onChange={(e) => {
                  setShowGrid(e.target.checked);
                  localStorage.setItem('rustysdr.map.grid', e.target.checked ? 'on' : 'off');
                }}
              />
              {t.map.grid}
            </label>
            <label className="check" title={t.stations.title}>
              <input
                type="checkbox"
                checked={showStations}
                onChange={(e) => {
                  setShowStations(e.target.checked);
                  localStorage.setItem('rustysdr.map.stations', e.target.checked ? 'on' : 'off');
                }}
              />
              {t.map.stationsNow}
            </label>
            {hasSky && (
              <label className="check">
                <input
                  type="checkbox"
                  checked={showSky}
                  onChange={(e) => {
                    setShowSky(e.target.checked);
                    localStorage.setItem('rustysdr.map.satellites', e.target.checked ? 'on' : 'off');
                  }}
                />
                {t.satellites.title}
                <a href="/satellites">{t.satellites.see}</a>
              </label>
            )}
          </section>
          <div className="map-pair">
            <section>
              <h3>{t.map.band}</h3>
              <select value={band} onChange={(e) => setBand(e.target.value)}>
                <option value="">{t.map.allBands}</option>
                {bands.map((b) => (
                  <option key={b} value={b}>
                    {bandLabel(b, t)}
                  </option>
                ))}
              </select>
            </section>
            <section>
              <h3>{t.map.period}</h3>
              <select value={hours} onChange={(e) => setHours(Number(e.target.value))}>
                {PERIODS.filter((h) => h <= (info?.hours ?? 24)).map((h) => (
                  <option key={h} value={h}>
                    {t.map.lastHours(h)}
                  </option>
                ))}
              </select>
            </section>
          </div>
          <section>
            <h3>{t.map.colorBy}</h3>
            <div className="seg">
              <button className={`chip ${colorBy === 'band' ? 'active' : ''}`} onClick={() => setColorBy('band')}>
                {t.map.band}
              </button>
              <button className={`chip ${colorBy === 'mode' ? 'active' : ''}`} onClick={() => setColorBy('mode')}>
                {t.controls.mode}
              </button>
            </div>
          </section>
          <section className="recent">
            <h3>{t.map.recent}</h3>
            {recent.length === 0 && <p className="muted">{t.map.empty}</p>}
            <ul>
              {recent.map((s) => (
                <li key={`${s.callsign}-${s.mode}-${s.band}`}>
                  <button
                    onClick={() => {
                      if (s.symbol || s.mode === 'ais' || isPlane(s)) {
                        map.current?.setView([s.lat, s.lon], isPlane(s) && !s.lora ? 9 : 12);
                        return;
                      }
                      const b = squareBounds(s.locator);
                      if (b) map.current?.fitBounds(b, { maxZoom: 7 });
                    }}
                  >
                    {s.symbol && <Glyph name={aprsSymbol(s.symbol, t).icon} />}
                    {(s.mode === 'ais' || isPlane(s)) && <Icon html={spotIcon(s, 18)} />}
                    <b>{s.name ?? s.callsign}</b> <span className="muted">{s.locator}</span>
                    <span className="right muted">
                      {MODE_LABELS[s.mode]} {bandLabel(s.band, t)} · {ago(s.time, now, t)}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </section>
        </aside>
        <div className="map-area">
          <div className="map-canvas" ref={el} />
          {showStations && (
            <div className="map-search">
              <input
                type="search"
                value={search}
                placeholder={t.stations.search}
                aria-label={t.stations.search}
                onChange={(e) => setSearch(e.target.value)}
              />
              {stations ? (
                <p className="map-note">
                  {t.stations.found(found.length, found.filter((s) => s.site.lat === null).length)}{' '}
                  <a href="http://www.eibispace.de/" target="_blank" rel="noreferrer">
                    EiBi
                  </a>
                </p>
              ) : (
                <p className={`map-note ${problem ? 'bad' : ''}`}>{problem ?? t.settings.loading}</p>
              )}
              {tuned && (
                <p className={`map-note ${tuned.ok ? '' : 'bad'}`} role="status">
                  {tuned.ok ? '✓' : '✗'} {tuned.text}
                </p>
              )}
            </div>
          )}
          {(colors.length > 0 || kinds.length > 0) && (
            <div className={`map-legend ${showLegend ? 'open' : ''}`}>
              <button
                aria-expanded={showLegend}
                onClick={() => {
                  setShowLegend(!showLegend);
                  localStorage.setItem('rustysdr.map.legend', showLegend ? 'off' : 'on');
                }}
              >
                {t.map.legend} <Glyph name={showLegend ? 'down' : 'up'} size={14} />
              </button>
              {showLegend && (
                <div className="legend">
                  {colors.map(([color, label]) => (
                    <span key={label}>
                      <span className="swatch" style={{ background: color }} /> {label}
                    </span>
                  ))}
                  {kinds.map((k) => (
                    <span key={k} className="icon-key">
                      <Icon html={kindIcon(k, 18)} /> {t.map.iconKinds[k]}
                    </span>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
