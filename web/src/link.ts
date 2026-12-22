// Enlaces con lo que se ve y se escucha: `/#freq=7.074&mode=usb&filter=300,2700…`. Todo es opcional,
// y lo que no está no se toca. Va después del `#` para poder cambiarlo a mano sin recargar la página.
import { create } from 'zustand';
import { audioPlayer } from './audio';
import { profileFor, type ProfileRef } from './bookmarks';
import { connection } from './connection';
import { LANGS, currentLang, t, visitLang, type Lang } from './i18n';
import { PALETTE_NAMES, type PaletteName } from './palette';
import type { ModeName, ServerStats } from './protocol';
import { useApp } from './store';
import { THEME_NAMES, useTheme, type ThemeName } from './theme';
import { MODE_LABELS, STEPS, maxZoom, viewRange } from './tuning';

/** Lo que se muestra o se oculta, con su nombre en el enlace. */
const PARTS = {
  spectrum: 'showSpectrum',
  bands: 'showBands',
  marks: 'showMarks',
  stations: 'showStations',
  status: 'showStatus',
} as const;

interface LinkStore {
  /** Cambiar de perfil afecta a otros: qué perfil, a cuántos, y qué hacer con la respuesta. */
  ask: { profile: string; others: number; answer: (yes: boolean) => void } | null;
  /** Hay que escuchar, por un enlace o porque se recargó la página, y el navegador pide un clic antes de dejar
   *  salir sonido. */
  listen: 'shared' | 'again' | null;
}
export const useLink = create<LinkStore>(() => ({ ask: null, listen: null }));

const isMode = (m: string | null): m is ModeName => m !== null && Object.hasOwn(MODE_LABELS, m);

// --- Armar ---

/** Deja a la vista lo que no hace falta codificar. Los paréntesis sí: hay programas que cortan ahí el enlace. */
const encode = (s: string) =>
  encodeURIComponent(s)
    .replace(/[()'!*]/g, (c) => `%${c.charCodeAt(0).toString(16)}`)
    .replace(/%2C/g, ',')
    .replace(/%20/g, '+');

const mhz = (hz: number) => String(Number((hz / 1e6).toFixed(6)));
const onOff = (on: boolean) => (on ? 'on' : 'off');

/** El enlace a lo que se está viendo; con `full`, también los controles y el aspecto. */
export function buildLink(full: boolean): string {
  const s = useApp.getState();
  const { rx } = s;
  const base = location.origin + location.pathname;
  if (!rx) return base;
  const receiver = s.receivers.find((r) => r.id === rx.receiver);
  const parts: [string, string][] = [
    ['freq', mhz(rx.center_hz + s.tunedOffset)],
    ['mode', s.mode],
    ['filter', `${s.lowCut},${s.highCut}`],
  ];
  const profile = receiver?.profiles[rx.profile]?.name;
  if (profile) parts.push(['profile', profile]);
  if (s.receivers.length > 1) parts.push(['rx', rx.receiver]);
  if (full) {
    const { theme, palette } = useTheme.getState();
    parts.push(
      ['step', s.stepOverride ? String(s.stepOverride) : 'auto'],
      ['sq', s.squelchAuto ? 'auto' : s.squelchDb === null ? 'off' : String(Math.round(s.squelchDb))],
      ['nr', s.nr === 'manual' ? String(s.nrDb) : s.nr],
      ['vol', String(Math.round(s.volume * 100))],
      ['mute', onOff(s.muted)],
      ['play', onOff(s.audioOn)],
      ['zoom', String(Number(s.zoom.toFixed(2)))],
    );
    if (s.zoom > 1) parts.push(['view', mhz(rx.center_hz + s.viewCenter)]);
    const shown = Object.entries(PARTS).filter(([, key]) => s[key]);
    parts.push(
      ['contrast', s.wfAuto ? 'auto' : 'off'],
      ['show', shown.map(([name]) => name).join(',') || 'none'],
      ['panel', onOff(s.panelOpen)],
      ['theme', theme],
      ['colors', palette ?? 'auto'],
      ['lang', currentLang()],
    );
  }
  return `${base}#${parts.map(([k, v]) => `${k}=${encode(v)}`).join('&')}`;
}

// --- Aplicar ---

const number = (v: string | null) => (v?.trim() ? Number(v.replace(',', '.')) : NaN);
const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));
const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
const covers = (r: ProfileRef, hz: number) => Math.abs(hz - r.p.center_hz) <= r.p.sample_rate / 2;

/** Espera a que se cumpla algo en el estado; `false` si no pasó a tiempo. */
function until(ready: () => boolean, ms: number): Promise<boolean> {
  if (ready()) return Promise.resolve(true);
  return new Promise((done) => {
    const finish = (ok: boolean) => {
      off();
      clearTimeout(timer);
      done(ok);
    };
    const off = useApp.subscribe(() => ready() && finish(true));
    const timer = setTimeout(() => finish(false), ms);
  });
}

function allProfiles(): ProfileRef[] {
  return useApp.getState().receivers.flatMap((r) => r.profiles.map((p, profile) => ({ receiver: r.id, profile, p })));
}

/** La frecuencia en Hz. Se escribe en MHz, pero se entiende también en kHz o en Hz si ningún perfil llega a tanto. */
function frequency(v: string | null, inHz: boolean): number | null {
  const f = number(v);
  if (!(f > 0)) return null;
  const scales = inHz && f >= 100_000 ? [1] : [1e6, 1e3, 1];
  const fits = scales.map((s) => Math.round(f * s)).find((hz) => allProfiles().some((r) => covers(r, hz)));
  return fits ?? Math.round(f * scales[0]);
}

/** Cuántos más están escuchando. */
async function others(): Promise<number> {
  try {
    const r = await fetch('/api/v2/stats');
    return r.ok ? Math.max(0, ((await r.json()) as ServerStats).clients - 1) : 0;
  } catch {
    return 0;
  }
}

const confirmChange = async (profile: string) => {
  // Si el servidor no va a dejar cambiar por haber otros, preguntar no sirve: contesta él.
  if (useApp.getState().profileChange !== 'everyone') return true;
  const count = await others();
  if (count === 0) return true;
  return new Promise<boolean>((done) => {
    // Si quedaba otra pregunta, esta la reemplaza.
    useLink.getState().ask?.answer(false);
    useLink.setState({
      ask: {
        profile,
        others: count,
        answer: (yes) => {
          useLink.setState({ ask: null });
          done(yes);
        },
      },
    });
  });
};

/** Aspecto y volumen: valen para esta visita, sin cambiar lo que cada uno tiene guardado. */
function applyLook(q: URLSearchParams) {
  const { set } = useApp.getState();
  const lang = q.get('lang');
  if (LANGS.some((l) => l.id === lang)) visitLang(lang as Lang);
  const theme = q.get('theme') as ThemeName;
  if (THEME_NAMES.includes(theme)) useTheme.setState({ theme });
  const colors = q.get('colors');
  if (colors === 'auto') useTheme.setState({ palette: null });
  else if (PALETTE_NAMES.includes(colors as PaletteName)) useTheme.setState({ palette: colors as PaletteName });
  const show = q.get('show')?.split(',');
  if (show) set(Object.fromEntries(Object.entries(PARTS).map(([name, key]) => [key, show.includes(name)])));
  if (q.has('panel')) set({ panelOpen: q.get('panel') !== 'off' });
  const volume = number(q.get('vol'));
  if (volume >= 0) set({ volume: clamp(volume / 100, 0, 1.5) });
  if (q.has('mute')) set({ muted: q.get('mute') === 'on' });
  const s = useApp.getState();
  audioPlayer.setVolume(s.muted ? 0 : s.volume);
}

/** Perfil, frecuencia, modo y filtro. Devuelve si quedó donde dice el enlace. */
async function applyTuning(q: URLSearchParams, inHz: boolean, entering: boolean, current: () => boolean): Promise<boolean> {
  const { rx } = useApp.getState();
  if (!rx) return false;
  const all = allProfiles();
  const here = all.find((r) => r.receiver === rx.receiver && r.profile === rx.profile);
  const hz = frequency(q.get('freq'), inHz);
  const named = all.filter((r) => r.p.name === q.get('profile'));
  let target = named.find((r) => r.receiver === q.get('rx')) ?? named.find((r) => r.receiver === rx.receiver) ?? named[0];
  // Si se cambió la frecuencia a mano, el perfil del enlace puede no llegar.
  if (hz !== null && (!target || !covers(target, hz))) {
    const found = here && covers(here, hz) ? here : profileFor(hz);
    if (!found) {
      useApp.getState().set({ error: t().bookmarks.noProfile(hz / 1e6) });
      return false;
    }
    target = found;
  }
  target ??= here!;

  const changes = target !== here;
  if (changes) {
    if (!(await confirmChange(target.p.name))) {
      if (!current() || !here || hz === null || !covers(here, hz)) return false;
    } else {
      if (!current()) return false;
      useApp.getState().set({ error: null });
      connection.send({ type: 'select_profile', receiver: target.receiver, profile: target.profile });
      const arrived = () => {
        const now = useApp.getState().rx;
        return now?.receiver === target.receiver && now.profile === target.profile;
      };
      const refused = () => useApp.getState().error !== null;
      if (!(await until(() => arrived() || refused(), 10_000)) || !arrived()) return false;
      // Atrás de eso llegan la sintonía y el contraste del perfil.
      await sleep(300);
      if (!current()) return false;
    }
  }

  const before = useApp.getState();
  const wanted = q.get('mode')?.toLowerCase() ?? null;
  // Sin modo en el enlace queda el que estaba; al entrar no había ninguno, y vale el del perfil.
  const mode = isMode(wanted) ? wanted : changes && !entering ? modeHere : before.mode;
  const [low, high] = q.get('filter')?.split(',').map(Number) ?? [];
  const filter = low < high ? ([Math.round(low), Math.round(high)] as const) : ([] as const);
  if (hz !== null || mode !== before.mode || filter.length)
    connection.tune(hz === null ? before.tunedOffset : hz - before.rx!.center_hz, mode, ...filter);
  return true;
}

/** Los controles que dependen de dónde se está sintonizado. */
function applyControls(q: URLSearchParams) {
  const { set, rx } = useApp.getState();
  const step = q.get('step');
  if (step === 'auto') set({ stepOverride: null });
  else if (STEPS.includes(Number(step))) set({ stepOverride: Number(step) });
  const sq = q.get('sq');
  if (sq === 'auto') connection.setSquelchAuto();
  else if (sq === 'off') connection.setSquelch(null);
  else if (number(sq) < 0) connection.setSquelch(clamp(Math.round(number(sq)), -119, -10));
  const nr = q.get('nr');
  if (nr === 'off' || nr === 'auto') connection.setNoiseReduction(nr, undefined, false);
  else if (number(nr) > 0) connection.setNoiseReduction('manual', clamp(Math.round(number(nr)), 1, 30), false);
  if (q.has('contrast')) set({ wfAuto: q.get('contrast') !== 'off' });
  const zoom = number(q.get('zoom'));
  if (zoom >= 1 && rx) {
    const next = Math.min(maxZoom(rx.fft_size), zoom);
    const view = number(q.get('view')) * 1e6 - rx.center_hz;
    const center = Number.isFinite(view) ? view : useApp.getState().tunedOffset;
    set({ zoom: next, viewCenter: viewRange(rx.sample_rate, next, center).center });
  }
}

function applyAudio(q: URLSearchParams) {
  const { audioOn } = useApp.getState();
  if (q.get('play') === 'off' && audioOn) void connection.setAudio(false);
  if (q.get('play') !== 'on' || audioOn) return;
  if (navigator.userActivation?.hasBeenActive) void connection.setAudio(true);
  else useLink.setState({ listen: 'shared' });
}

/** El enlace que se está aplicando: uno nuevo deja sin efecto al anterior. */
let applying = 0;
let busy = false;
/** El modo antes de cambiar de perfil. */
let modeHere: ModeName = 'nfm';

async function apply(text: string, inHz: boolean, entering: boolean) {
  const q = new URLSearchParams(text);
  const id = ++applying;
  const current = () => id === applying;
  busy = true;
  applyLook(q);
  const ready = () => {
    const s = useApp.getState();
    return s.status === 'open' && s.rx !== null && s.modes.length > 0;
  };
  // Con margen: puede faltar que escriban la contraseña para escuchar.
  await until(ready, 10 * 60_000);
  // Recién conectado, falta que llegue la sintonía inicial.
  if (entering) await sleep(300);
  if (current() && ready()) {
    modeHere = useApp.getState().mode;
    const there = await applyTuning(q, inHz, entering, current);
    if (current()) {
      if (there) applyControls(q);
      applyAudio(q);
    }
  }
  if (current()) busy = false;
}

/** Atiende el enlace con el que se entró y los cambios a mano, y mantiene la dirección al día. */
export function listenForLinks(): () => void {
  let written = '';
  let timer: ReturnType<typeof setTimeout> | null = null;

  const write = () => {
    timer = null;
    const { rx, tunedOffset, mode } = useApp.getState();
    if (busy || !rx) return;
    const next = `#freq=${mhz(rx.center_hz + tunedOffset)}&mode=${mode}`;
    if (next === written && location.hash === next) return;
    written = next;
    history.replaceState(null, '', location.pathname + next);
  };
  // Los navegadores limitan cuántas veces se puede cambiar la dirección: una por segundo alcanza.
  const schedule = () => (timer ??= setTimeout(write, 1000));

  const onHash = () => {
    if (location.hash === written) return;
    void apply(location.hash.slice(1), false, false).then(schedule);
  };
  window.addEventListener('hashchange', onHash);
  const off = useApp.subscribe((s, prev) => {
    if (s.tunedOffset !== prev.tunedOffset || s.mode !== prev.mode || s.rx !== prev.rx) schedule();
  });

  const query = location.search.length > 1 && new URLSearchParams(location.search).has('freq');
  const start = location.hash.length > 1 ? location.hash.slice(1) : query ? location.search.slice(1) : '';
  // Los enlaces con `?freq=` (los del mapa y los viejos) van en Hz.
  if (start) void apply(start, location.hash.length <= 1, true).then(schedule);
  return () => {
    applying++;
    busy = false;
    off();
    if (timer) clearTimeout(timer);
    window.removeEventListener('hashchange', onHash);
  };
}
