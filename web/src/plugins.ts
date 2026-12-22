// Agregados de la carpeta `plugins` del servidor, y lo que pueden usar de la página.
import { goTo } from './bookmarks';
import type { ModeName } from './protocol';
import { useApp } from './store';

export interface PluginApi {
  /** Versión de RustySDR. */
  version: string;
  /** Sintoniza (Hz); si hace falta, cambia de perfil. Devuelve si se pudo. */
  tune(freq_hz: number, mode?: ModeName): boolean;
  /** Lo que se escucha en este momento. */
  state(): { freq_hz: number; mode: ModeName; low_cut: number; high_cut: number; smeter_db: number | null; audio: boolean };
  /** Avisa en cada cambio. Devuelve cómo dejar de avisar. */
  subscribe(fn: (state: ReturnType<PluginApi['state']>) => void): () => void;
}

declare global {
  interface Window {
    RustySDR?: PluginApi;
  }
}

const state: PluginApi['state'] = () => {
  const s = useApp.getState();
  return {
    freq_hz: s.rx ? Math.round(s.rx.center_hz + s.tunedOffset) : 0,
    mode: s.mode,
    low_cut: s.lowCut,
    high_cut: s.highCut,
    smeter_db: s.smeterDb,
    audio: s.audioOn,
  };
};

let loaded = false;

export async function loadPlugins() {
  if (loaded) return;
  loaded = true;
  try {
    const r = await fetch('/api/v2/plugins');
    const names = r.ok ? ((await r.json()) as string[]) : [];
    if (names.length === 0) return;
    window.RustySDR = {
      get version() {
        return useApp.getState().version;
      },
      tune: (freq_hz, mode) => goTo({ freq_hz: Math.round(freq_hz), mode: mode ?? useApp.getState().mode }),
      state,
      subscribe(fn) {
        let last = JSON.stringify(state());
        return useApp.subscribe(() => {
          const now = state();
          const text = JSON.stringify(now);
          if (text === last) return;
          last = text;
          fn(now);
        });
      },
    };
    for (const name of names) {
      if (name.endsWith('.css')) {
        const link = document.createElement('link');
        link.rel = 'stylesheet';
        link.href = `/plugins/${name}`;
        document.head.append(link);
      } else {
        const script = document.createElement('script');
        script.type = 'module';
        script.src = `/plugins/${name}`;
        document.head.append(script);
      }
    }
  } catch {
    // Sin agregados la página anda igual.
  }
}
