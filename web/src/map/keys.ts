// Los mapas que piden una clave, y si la que hay sirve. Se comprueba desde el navegador, que es quien pide las imágenes:
// las claves pueden estar limitadas a un sitio.
import { useEffect, useState } from 'react';
import type { MapStyle } from '../protocol';

export type Provider = 'carto' | 'stadia';
export type Keys = Record<Provider, string>;
/** `unknown`: no se pudo preguntar. */
export type KeyState = 'empty' | 'checking' | 'valid' | 'invalid' | 'unknown';

/** De quién es un mapa, si pide clave. */
export const provider = (style: MapStyle): Provider | null =>
  style.startsWith('carto-') ? 'carto' : style.startsWith('stadia-') ? 'stadia' : null;

const CARTO = 'https://a.basemaps.cartocdn.com/light_all/0/0/0.png';
const STADIA = 'https://tiles.stadiamaps.com/tiles/alidade_smooth/0/0/0.png?api_key=';

async function image(url: string): Promise<Uint8Array> {
  const r = await fetch(url, { cache: 'no-store' });
  if (!r.ok) throw new Error(String(r.status));
  return new Uint8Array(await r.arrayBuffer());
}

/** Con una clave que no conoce, CARTO contesta lo mismo que sin clave: un cartel que la pide. */
async function carto(key: string): Promise<KeyState> {
  const sign = await image(CARTO).catch(() => null);
  if (!sign) return 'unknown';
  // Si está limitada a otro sitio, contesta con un error.
  const tile = await image(`${CARTO}?key=${encodeURIComponent(key)}`).catch(() => null);
  return tile && (tile.length !== sign.length || tile.some((b, i) => b !== sign[i])) ? 'valid' : 'invalid';
}

/** Desde la red local Stadia no mira la clave. Para que la mire, se pregunta desde un marco aislado, que no dice de
 *  qué página viene. */
function anonymous(url: string): Promise<number> {
  return new Promise((done) => {
    const frame = document.createElement('iframe');
    const finish = (status: number) => {
      removeEventListener('message', hear);
      clearTimeout(timer);
      frame.remove();
      done(status);
    };
    const hear = (e: MessageEvent) => {
      if (e.source === frame.contentWindow) finish(Number(e.data));
    };
    const timer = setTimeout(() => finish(0), 10_000);
    addEventListener('message', hear);
    frame.setAttribute('sandbox', 'allow-scripts');
    frame.hidden = true;
    const target = JSON.stringify(url).replace(/</g, '\\u003c');
    frame.srcdoc = `<meta name="referrer" content="no-referrer"><script>fetch(${target},{cache:'no-store'}).then(r=>r.status,()=>0).then(s=>parent.postMessage(s,'*'))</script>`;
    document.body.append(frame);
  });
}

async function stadia(key: string): Promise<KeyState> {
  const status = await anonymous(STADIA + encodeURIComponent(key));
  return status === 0 || status >= 500 ? 'unknown' : status < 400 ? 'valid' : 'invalid';
}

const CHECKS = { carto, stadia };
/** Lo ya preguntado, mientras la página siga abierta. */
const known = new Map<string, KeyState>();

function useKey(who: Provider, key: string | undefined, wait: number): KeyState {
  const id = `${who} ${key}`;
  const [last, setLast] = useState<{ id: string; state: KeyState } | null>(null);
  useEffect(() => {
    if (!key || known.has(id)) return;
    let stopped = false;
    const timer = setTimeout(() => {
      void CHECKS[who](key).then((state) => {
        // Si fue un corte, la próxima vez se vuelve a preguntar.
        if (state !== 'unknown') known.set(id, state);
        if (!stopped) setLast({ id, state });
      });
    }, wait);
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [who, key, id, wait]);
  // Sin definir: todavía no se sabe si hay una.
  return key === '' ? 'empty' : (known.get(id) ?? (last?.id === id ? last.state : 'checking'));
}

/** Si sirve cada clave. `wait`: cuánto esperar antes de preguntar, si se está escribiendo (ms). */
export function useKeys(keys: Partial<Keys>, wait = 0): Record<Provider, KeyState> {
  return { carto: useKey('carto', keys.carto, wait), stadia: useKey('stadia', keys.stadia, wait) };
}

/** Si se puede elegir este mapa. */
export function usable(style: MapStyle, states: Record<Provider, KeyState>): boolean {
  const who = provider(style);
  return !who || states[who] === 'valid';
}
