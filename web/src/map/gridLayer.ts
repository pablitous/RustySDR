// La grilla Maidenhead sobre el mapa: campos (GF), cuadros (GF05), subcuadros (GF05te) y, bien de
// cerca, los de ocho caracteres. Siempre se dibuja la división más fina en la que entra el nombre.
import L from 'leaflet';

/** Ancho y alto de cada división (grados), y cuánto tiene que medir en pantalla para usarla. */
const LEVELS = [
  { w: 20, h: 10, min: 0 },
  { w: 2, h: 1, min: 40 },
  { w: 2 / 24, h: 1 / 24, min: 52 },
  { w: 2 / 240, h: 1 / 240, min: 64 },
];

/** Nombre del cuadro que contiene un punto, con `level + 1` pares de caracteres. */
export function gridName(lat: number, lon: number, level: number): string {
  let x = (((lon + 180) % 360) + 360) % 360;
  let y = lat + 90;
  let name = '';
  for (let i = 0; i <= level; i++) {
    const { w, h } = LEVELS[i];
    const [a, b] = [Math.floor(x / w), Math.floor(y / h)];
    const base = i % 2 ? 48 : i === 0 ? 65 : 97;
    name += String.fromCharCode(base + a, base + b);
    x -= a * w;
    y -= b * h;
  }
  return name;
}

/** Qué división se usa con cuadros de este ancho por grado (píxeles). */
export function gridLevel(perDegree: number): number {
  let level = 0;
  while (level + 1 < LEVELS.length && LEVELS[level + 1].w * perDegree >= LEVELS[level + 1].min) level++;
  return level;
}

export class GridLayer extends L.Layer {
  private canvas = document.createElement('canvas');
  private frame = 0;

  constructor(private dark = false) {
    super();
    this.canvas.className = 'map-grid leaflet-zoom-hide';
  }

  setDark(dark: boolean) {
    this.dark = dark;
    this.later();
  }

  onAdd(map: L.Map): this {
    // Encima del mapa y debajo de las estaciones.
    const pane = map.getPane('grid') ?? map.createPane('grid');
    pane.style.zIndex = '350';
    pane.style.pointerEvents = 'none';
    pane.append(this.canvas);
    map.on('move zoomend resize viewreset', this.later, this);
    this.draw();
    return this;
  }

  onRemove(map: L.Map): this {
    map.off('move zoomend resize viewreset', this.later, this);
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.canvas.remove();
    return this;
  }

  private later() {
    this.frame ||= requestAnimationFrame(() => {
      this.frame = 0;
      this.draw();
    });
  }

  private draw() {
    const map = this._map;
    if (!map) return;
    const { x: width, y: height } = map.getSize();
    const ratio = window.devicePixelRatio || 1;
    this.canvas.width = Math.round(width * ratio);
    this.canvas.height = Math.round(height * ratio);
    this.canvas.style.width = `${width}px`;
    this.canvas.style.height = `${height}px`;
    L.DomUtil.setPosition(this.canvas, map.containerPointToLayerPoint([0, 0]));
    const g = this.canvas.getContext('2d')!;
    g.scale(ratio, ratio);

    const [nw, se] = [map.containerPointToLatLng([0, 0]), map.containerPointToLatLng([width, height])];
    const level = gridLevel((256 * 2 ** map.getZoom()) / 360);
    const { w, h } = LEVELS[level];
    // Por número de cuadro y no sumando grados: así no se acumula el error.
    const [west, east] = [Math.floor((nw.lng + 180) / w), Math.ceil((se.lng + 180) / w)];
    const [south, north] = [Math.max(0, Math.floor((se.lat + 90) / h)), Math.min(180 / h, Math.ceil((nw.lat + 90) / h))];
    const px = (i: number) => map.latLngToContainerPoint([0, i * w - 180]).x;
    // La proyección no llega a los polos.
    const py = (j: number) => map.latLngToContainerPoint([Math.max(-85.06, Math.min(85.06, j * h - 90)), 0]).y;
    const [top, bottom] = [Math.max(0, py(180 / h)), Math.min(height, py(0))];

    const line = this.dark ? '226, 232, 240' : '30, 41, 59';
    // Las divisiones de la anterior (cada 10, o cada 24 en los subcuadros) van más marcadas.
    const every = level === 0 ? 0 : level === 2 ? 24 : 10;
    const stroke = (n: number, path: () => void) => {
      const strong = every > 0 && ((n % every) + every) % every === 0;
      g.strokeStyle = `rgb(${line}, ${strong ? 0.75 : 0.35})`;
      g.lineWidth = strong ? 1.5 : 1;
      g.beginPath();
      path();
      g.stroke();
    };
    for (let i = west; i <= east; i++) {
      const x = px(i);
      stroke(i, () => (g.moveTo(x, top), g.lineTo(x, bottom)));
    }
    for (let j = south; j <= north; j++) {
      const y = py(j);
      stroke(j, () => (g.moveTo(0, y), g.lineTo(width, y)));
    }

    // Con el mundo entero en pantalla los nombres no entran.
    if (px(1) - px(0) < 24) return;
    g.font = `600 ${level === 0 ? 13 : 11}px system-ui, sans-serif`;
    g.textAlign = 'center';
    g.textBaseline = 'middle';
    g.lineJoin = 'round';
    g.lineWidth = 3;
    g.strokeStyle = this.dark ? 'rgb(11 15 20 / 0.75)' : 'rgb(255 255 255 / 0.8)';
    g.fillStyle = this.dark ? '#f1f5f9' : '#1e293b';
    for (let j = south; j < north; j++) {
      const [below, above] = [py(j), py(j + 1)];
      if (below - above < 14) continue;
      const lat = (j + 0.5) * h - 90;
      for (let i = west; i < east; i++) {
        const name = gridName(lat, (i + 0.5) * w - 180, level);
        const at = [(px(i) + px(i + 1)) / 2, (below + above) / 2] as const;
        g.strokeText(name, ...at);
        g.fillText(name, ...at);
      }
    }
  }
}
