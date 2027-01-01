// Colores de la interfaz y de la cascada. Cada uno elige los suyos y quedan guardados en su navegador.

import { create } from 'zustand';
import { PALETTE_NAMES, buildPalette, type PaletteName } from './palette';

interface Theme {
  /** La paleta de la cascada que mejor le queda. */
  palette: PaletteName;
  light?: boolean;
  bg: string;
  panel: string;
  line: string;
  text: string;
  muted: string;
  accent: string;
  /** Texto sobre un botón del color de acento. */
  onAccent: string;
  ok: string;
  warn: string;
  bad: string;
  /** El filtro y la frecuencia sintonizada: se tienen que ver sobre la cascada y sobre el fondo. */
  mark: string;
  /** Lo que escuchan los demás: distinto de `mark`, y a la vista en los mismos lugares. */
  others: string;
  /** El engranaje del logo. */
  logo: string;
}

const NIGHT: Theme = {
  palette: 'rusty',
  bg: '#0b0f14',
  panel: '#111821',
  line: '#1f2a37',
  text: '#e2e8f0',
  muted: '#94a3b8',
  accent: '#38bdf8',
  onAccent: '#04121c',
  ok: '#4ade80',
  warn: '#facc15',
  bad: '#f87171',
  mark: '#facc15',
  others: '#7dd3fc',
  logo: '#f0703a',
};

export const THEMES = {
  night: NIGHT,
  black: { ...NIGHT, bg: '#000000', panel: '#0a0a0a', line: '#292929', text: '#f5f5f5', muted: '#a3a3a3' },
  gray: { ...NIGHT, bg: '#1a1b1e', panel: '#24262a', line: '#3b3e45', text: '#ececee', muted: '#abaeb8', accent: '#7cc4ff' },
  light: {
    palette: 'rusty',
    light: true,
    bg: '#f3f5f8',
    panel: '#ffffff',
    line: '#d3dae4',
    text: '#0f172a',
    muted: '#526075',
    accent: '#0369a1',
    onAccent: '#ffffff',
    ok: '#15803d',
    warn: '#92580a',
    bad: '#b91c1c',
    mark: '#ea580c',
    others: '#0284c7',
    logo: '#d9541e',
  },
  green: {
    ...NIGHT,
    palette: 'green',
    bg: '#040a06',
    panel: '#09130c',
    line: '#1b3323',
    text: '#c9f7d5',
    muted: '#7db58c',
    accent: '#4ade80',
    ok: '#bef264',
    logo: '#4ade80',
  },
  amber: {
    ...NIGHT,
    palette: 'amber',
    bg: '#0d0904',
    panel: '#171007',
    line: '#3a2a11',
    text: '#fde8c4',
    muted: '#c2a26c',
    accent: '#fbbf24',
    onAccent: '#1c1203',
    warn: '#fde047',
    mark: '#fef08a',
    logo: '#fbbf24',
  },
  red: {
    ...NIGHT,
    palette: 'red',
    bg: '#0a0303',
    panel: '#140606',
    line: '#401616',
    text: '#fca5a5',
    muted: '#c07070',
    accent: '#f87171',
    onAccent: '#1c0404',
    ok: '#fb923c',
    warn: '#fdba74',
    bad: '#ff4d4d',
    mark: '#fdba74',
    others: '#ffe4e6',
    logo: '#f87171',
  },
} satisfies Record<string, Theme>;

export type ThemeName = keyof typeof THEMES;
export const THEME_NAMES = Object.keys(THEMES) as ThemeName[];

const THEME_KEY = 'rustysdr.theme';
const PALETTE_KEY = 'rustysdr.palette';
const isTheme = (v: unknown): v is ThemeName => THEME_NAMES.includes(v as ThemeName);
const isPalette = (v: unknown): v is PaletteName => PALETTE_NAMES.includes(v as PaletteName);

interface ThemeStore {
  theme: ThemeName;
  /** La paleta elegida, o `null` para usar la del tema. */
  palette: PaletteName | null;
}

function saved(): ThemeStore {
  const theme = localStorage.getItem(THEME_KEY);
  const palette = localStorage.getItem(PALETTE_KEY);
  return { theme: isTheme(theme) ? theme : 'night', palette: isPalette(palette) ? palette : null };
}

export const useTheme = create<ThemeStore>(saved);

export function setTheme(theme: ThemeName) {
  localStorage.setItem(THEME_KEY, theme);
  useTheme.setState({ theme });
}

export function setPalette(palette: PaletteName | null) {
  if (palette) localStorage.setItem(PALETTE_KEY, palette);
  else localStorage.removeItem(PALETTE_KEY);
  useTheme.setState({ palette });
}

const rgb = (hex: string) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)).join(' ');

/** Lo que usan los lienzos, que no leen el CSS. */
export interface CanvasColors {
  /** 256 colores RGBA. */
  palette: Uint8Array;
  /** Línea del espectro, de arriba y de abajo. */
  top: string;
  bottom: string;
  fill: string;
  peaks: string;
  grid: string;
}

function canvasColors({ theme, palette }: ThemeStore): CanvasColors {
  const c: Theme = THEMES[theme];
  const p = buildPalette(palette ?? c.palette);
  const at = (i: number) => `rgb(${p[i * 4]} ${p[i * 4 + 1]} ${p[i * 4 + 2]})`;
  // Una paleta clara sobre fondo claro (o al revés) no se vería: ahí la línea va del color de acento.
  const visible = !c.light && palette !== 'paper';
  return {
    palette: p,
    top: visible ? at(230) : c.accent,
    bottom: visible ? at(60) : c.accent,
    fill: `rgb(${rgb(c.accent)} / 0.1)`,
    peaks: `rgb(${rgb(c.mark)} / ${c.light ? 0.6 : 0.35})`,
    grid: `rgb(${rgb(c.muted)} / ${c.light ? 0.3 : 0.12})`,
  };
}

export let canvas = canvasColors(useTheme.getState());

function apply(s: ThemeStore) {
  canvas = canvasColors(s);
  const c: Theme = THEMES[s.theme];
  const root = document.documentElement;
  root.style.colorScheme = c.light ? 'light' : 'dark';
  for (const k of ['bg', 'panel', 'line', 'text', 'muted', 'accent', 'onAccent', 'ok', 'warn', 'bad', 'mark', 'others', 'logo'] as const) {
    const name = k === 'onAccent' ? '--on-accent' : `--${k}`;
    root.style.setProperty(name, c[k]);
    root.style.setProperty(`${name}-rgb`, rgb(c[k]));
  }
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', c.bg);
}
apply(useTheme.getState());
useTheme.subscribe(apply);

// Si se cambia en otra pestaña (mapa, configuración), esta también cambia.
window.addEventListener('storage', (ev) => {
  if (ev.key === THEME_KEY || ev.key === PALETTE_KEY) useTheme.setState(saved());
});
