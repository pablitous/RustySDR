// Sintonía a la par con un equipo de radio (Hamlib): el último que se movió manda.
import { create } from 'zustand';
import { goTo } from './bookmarks';
import type { ModeName } from './protocol';
import { ApiError, call } from './settings/api';
import { useApp } from './store';

interface RigState {
  enabled: boolean;
  freq_hz?: number;
  mode?: ModeName | null;
}

interface RigStore {
  /** Hay un equipo configurado, y quien mira inició sesión. */
  available: boolean;
  on: boolean;
  error: string | null;
}

export const useRig = create<RigStore>(() => ({ available: false, on: false, error: null }));

const URL = '/api/v2/rig';
const EVERY = 500;

/** Se llama al saber quién inició sesión. Que el equipo no conteste no quita el botón. */
export async function findRig(user: string | null) {
  if (!user) {
    useRig.setState({ available: false, on: false, error: null });
    return;
  }
  try {
    useRig.setState({ available: (await call<RigState>('GET', URL)).enabled });
  } catch (e) {
    useRig.setState({ available: e instanceof ApiError && e.status === 502 });
  }
}

/** Modo analógico de fondo: para el equipo, FT8 es USB. */
const base = (mode: ModeName) => useApp.getState().modes.find((m) => m.name === mode)?.underlying ?? mode;
/** El equipo no distingue AM de SAM. */
const same = (a: ModeName, b: ModeName) => {
  const plain = (m: ModeName) => (base(m) === 'sam' ? 'am' : base(m));
  return plain(a) === plain(b);
};

export function setRig(on: boolean) {
  if (on === useRig.getState().on) return;
  useRig.setState({ on, error: null });
  if (on) void follow();
}

async function follow() {
  // Lo último que se sabe de cada lado, para ver cuál se movió. Al empezar manda el equipo.
  let radio: RigState | null = null;
  let mine = { freq: 0, mode: 'am' as ModeName };
  const here = () => {
    const s = useApp.getState();
    return { freq: s.rx ? Math.round(s.rx.center_hz + s.tunedOffset) : 0, mode: s.mode };
  };
  while (useRig.getState().on) {
    try {
      const now = await call<RigState>('GET', URL);
      if (!now.enabled) {
        useRig.setState({ available: false, on: false });
        return;
      }
      const me = here();
      if (!radio || now.freq_hz !== radio.freq_hz || now.mode !== radio.mode) {
        const mode = now.mode && !same(now.mode, me.mode) ? now.mode : me.mode;
        if (now.freq_hz !== me.freq || mode !== me.mode) goTo({ freq_hz: now.freq_hz!, mode });
        radio = now;
        // Si hubo que cambiar de perfil, la respuesta tarda un poco.
        await wait(EVERY);
        mine = here();
      } else if (me.freq !== mine.freq || me.mode !== mine.mode) {
        await call('PUT', URL, { freq_hz: me.freq, mode: me.mode });
        radio = await call<RigState>('GET', URL);
        mine = me;
      }
      if (useRig.getState().error) useRig.setState({ error: null });
    } catch (e) {
      useRig.setState({ error: e instanceof Error ? e.message : String(e) });
      if (e instanceof ApiError && e.status === 401) {
        useRig.setState({ available: false, on: false });
        return;
      }
      // El cambio que no se pudo mandar no se repite sin parar.
      mine = here();
      await wait(3000);
    }
    await wait(EVERY);
  }
}

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
