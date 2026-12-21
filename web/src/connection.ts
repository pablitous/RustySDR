// Conexión WebSocket con el servidor RustySDR (protocolo v2), con reconexión automática.
// Las filas de cascada y el audio NO pasan por React: van directo a WebGL y al AudioWorklet.

import { MAX_DECODED, useApp } from './store';
import { audioPlayer } from './audio';
import { decodeAdpcm, decodePcm16 } from './adpcm';
import { currentLang, useLang } from './i18n';
import {
  AudioFlags,
  FRAME_HEADER_LEN,
  FrameKind,
  PROTOCOL_VERSION,
  type ClientMessage,
  type ModeName,
  type ServerMessage,
} from './protocol';

type RowListener = (row: Uint8Array) => void;

class Connection {
  private ws: WebSocket | null = null;
  private rowListeners = new Set<RowListener>();
  private retry = 0;
  private audioRate = 12000;

  connect() {
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    const ws = new WebSocket(`${proto}://${location.host}/api/v2/ws`);
    ws.binaryType = 'arraybuffer';
    this.ws = ws;
    useApp.getState().set({ status: 'connecting' });

    ws.onopen = () => {
      this.retry = 0;
      this.send({ type: 'hello', protocol: PROTOCOL_VERSION, client: 'rsdr-web', lang: currentLang() });
      const { audioOn } = useApp.getState();
      if (audioOn) this.send({ type: 'audio', enabled: true });
      useApp.getState().set({ status: 'open', error: null });
    };
    ws.onmessage = (ev) => {
      if (typeof ev.data === 'string') this.onText(JSON.parse(ev.data) as ServerMessage);
      else this.onBinary(new Uint8Array(ev.data as ArrayBuffer));
    };
    ws.onclose = () => {
      useApp.getState().set({ status: 'closed', smeterDb: null });
      const delay = Math.min(10_000, 500 * 2 ** this.retry++);
      setTimeout(() => this.connect(), delay);
    };
  }

  send(msg: ClientMessage) {
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(msg));
  }

  onRow(fn: RowListener): () => void {
    this.rowListeners.add(fn);
    return () => this.rowListeners.delete(fn);
  }

  // --- Acciones de la interfaz ---

  tune(offset: number, mode?: ModeName, lowCut?: number, highCut?: number) {
    const s = useApp.getState();
    const m = mode ?? s.mode;
    // Respuesta inmediata en pantalla; el servidor confirma con demod_state.
    s.set({ tunedOffset: offset, mode: m });
    this.send({ type: 'tune', offset_hz: Math.round(offset), mode: m, low_cut: lowCut, high_cut: highCut });
  }

  setSquelch(db: number | null) {
    useApp.getState().set({ squelchDb: db });
    this.send({ type: 'set_squelch', db });
  }

  async setAudio(on: boolean) {
    useApp.getState().set({ audioOn: on });
    if (on) {
      await audioPlayer.start(this.audioRate);
      this.send({ type: 'audio', enabled: true });
    } else {
      this.send({ type: 'audio', enabled: false });
      await audioPlayer.stop();
      useApp.getState().set({ smeterDb: null });
    }
  }

  private onText(msg: ServerMessage) {
    const app = useApp.getState();
    switch (msg.type) {
      case 'welcome':
        app.set({ serverName: msg.name, version: msg.version, receivers: msg.receivers, modes: msg.modes });
        document.title = `${msg.name} · RustySDR`;
        break;
      case 'receiver_state': {
        const { type: _t, ...rx } = msg;
        // Al cambiar de perfil, el contraste automático sigue lo que pide el perfil.
        const changed = !app.rx || app.rx.receiver !== rx.receiver || app.rx.profile !== rx.profile;
        app.set(changed ? { rx, wfAuto: rx.waterfall_auto } : { rx });
        break;
      }
      case 'demod_state':
        app.set({
          mode: msg.mode,
          tunedOffset: msg.offset_hz,
          lowCut: msg.low_cut,
          highCut: msg.high_cut,
          squelchDb: msg.squelch_db,
        });
        break;
      case 'audio_format':
        this.audioRate = msg.sample_rate;
        if (app.audioOn && audioPlayer.sampleRate !== msg.sample_rate) void audioPlayer.start(msg.sample_rate);
        break;
      case 'smeter':
        app.set({ smeterDb: msg.db });
        break;
      case 'error':
        app.set({ error: msg.message });
        break;
      case 'decoded': {
        const { type: _t, ...d } = msg;
        const list = app.decoded.length >= MAX_DECODED ? app.decoded.slice(-MAX_DECODED + 1) : app.decoded;
        app.set({ decoded: [...list, d] });
        break;
      }
      case 'decoder_status':
        app.set({ decoder: { mode: msg.mode, problem: msg.problem } });
        break;
      case 'pong':
        break;
    }
  }

  private onBinary(data: Uint8Array) {
    if (data.length < FRAME_HEADER_LEN) return;
    const payload = data.subarray(FRAME_HEADER_LEN);
    if (data[0] === FrameKind.Waterfall) {
      for (const fn of this.rowListeners) fn(payload);
    } else if (data[0] === FrameKind.Audio) {
      const samples = data[1] === AudioFlags.Adpcm ? decodeAdpcm(payload) : decodePcm16(payload);
      audioPlayer.push(samples);
    }
  }
}

export const connection = new Connection();

// Los avisos y errores del servidor vienen en el idioma elegido.
useLang.subscribe((s, prev) => {
  if (s.lang !== prev.lang) connection.send({ type: 'set_lang', lang: s.lang });
});
