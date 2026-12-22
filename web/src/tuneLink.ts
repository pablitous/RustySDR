// Sintonizar desde otra pestaña (el mapa) o con una dirección: `/?freq=9420000&mode=am`.
import { goTo } from './bookmarks';
import type { ModeName } from './protocol';
import { useApp } from './store';
import { MODE_LABELS } from './tuning';

const CHANNEL = 'rustysdr.tune';

type Message = { ask: string } | { here: string; id: string } | { to: string; freq: number; mode: ModeName } | { from: string; ok: boolean };

const isMode = (m: string): m is ModeName => m in MODE_LABELS;

/** En el receptor: atiende los pedidos de otras pestañas y el de la dirección, si trae uno. */
export function listenForTuning(): () => void {
  const id = crypto.getRandomValues(new Uint32Array(1))[0].toString(36);
  const channel = new BroadcastChannel(CHANNEL);
  channel.onmessage = (ev: MessageEvent<Message>) => {
    const m = ev.data;
    if ('ask' in m) channel.postMessage({ here: m.ask, id });
    else if ('to' in m && m.to === id && isMode(m.mode))
      channel.postMessage({ from: id, ok: goTo({ freq_hz: m.freq, mode: m.mode }) });
  };

  const q = new URLSearchParams(location.search);
  const freq = Number(q.get('freq'));
  const mode = q.get('mode') ?? 'am';
  let off = () => {};
  if (freq > 0 && isMode(mode)) {
    history.replaceState(null, '', location.pathname);
    const start = () => {
      const { rx, modes } = useApp.getState();
      if (!rx || modes.length === 0) return false;
      goTo({ freq_hz: Math.round(freq), mode });
      return true;
    };
    // Recién cuando el servidor dice qué se está recibiendo.
    if (!start()) {
      off = useApp.subscribe(() => {
        if (useApp.getState().rx && useApp.getState().modes.length > 0) {
          off();
          // Después de que se guarde el estado inicial de la sintonía.
          setTimeout(start, 300);
        }
      });
    }
  }
  return () => {
    off();
    channel.close();
  };
}

/** En el mapa: sintoniza en una pestaña del receptor ya abierta (y avisa si pudo) o, si no hay, abre una. */
export function tuneElsewhere(freq: number, mode: ModeName, onDone: (ok: boolean) => void) {
  const channel = new BroadcastChannel(CHANNEL);
  const ask = Math.random().toString(36).slice(2);
  let chosen: string | null = null;
  const open = setTimeout(() => {
    channel.close();
    window.open(`/?freq=${freq}&mode=${mode}`, 'rustysdr');
  }, 300);
  channel.onmessage = (ev: MessageEvent<Message>) => {
    const m = ev.data;
    // Responden todas las que haya: se usa la primera.
    if ('here' in m && m.here === ask && !chosen) {
      clearTimeout(open);
      chosen = m.id;
      channel.postMessage({ to: m.id, freq, mode });
    } else if ('from' in m && m.from === chosen) {
      channel.close();
      onDone(m.ok);
    }
  };
  channel.postMessage({ ask });
}
