// Conexión WebSocket con el servidor RustySDR (protocolo v2), con reconexión automática.
// Las filas de cascada y el audio NO pasan por React: van directo a WebGL y al AudioWorklet.

import { MAX_CALLS, MAX_DECODED, MAX_TEXT, useApp, type Level } from './store';
import { audioPlayer } from './audio';
import { decodeAdpcm, decodePcm16 } from './adpcm';
import { opusPlayer } from './opus';
import { loadBookmarks } from './bookmarks';
import { clock } from './format';
import { currentLang, t, useLang } from './i18n';
import { expandRow } from './reducedRow';
import { liveImage } from './liveImage';
import { iqRecorder } from './iqRecorder';
import { recorder } from './recorder';
import {
  AudioFlags,
  FRAME_HEADER_LEN,
  FrameKind,
  PROTOCOL_VERSION,
  WaterfallFlags,
  type Bandplan,
  type CallInfo,
  type ClientMessage,
  type ModeName,
  type ServerMessage,
} from './protocol';

/** Mensajes del chat que se guardan en pantalla. */
const MAX_CHAT = 200;

/** El último mensaje de bienvenida que se leyó: vuelve a aparecer si lo cambian. */
const GREETING = 'rustysdr.greeting';

type RowListener = (row: Uint8Array) => void;

class Connection {
  private ws: WebSocket | null = null;
  private rowListeners = new Set<RowListener>();
  private audioRowListeners = new Set<RowListener>();
  private retry = 0;
  /** Dónde sintonizar cuando termine el cambio de perfil. */
  private pending: { receiver: string; profile: number; freq: number; mode: ModeName; until: number } | null = null;
  private audioRate = 12000;
  /** Bytes recibidos por el WebSocket: en total y solo de audio. */
  readonly received = { total: 0, audio: 0 };
  // Cambios de filtro: se envían espaciados, y mientras duran manda lo que muestra la pantalla.
  private filterSend: ReturnType<typeof setTimeout> | null = null;
  private filterHold: ReturnType<typeof setTimeout> | null = null;
  /** El último squelch puesto a mano, para volver a él. */
  private manualSquelch: number | null = null;
  /** Se está midiendo el ruido para arrancar el squelch manual. */
  private measuring = false;
  private heldFilter: { lowCut: number; highCut: number } | null = null;

  connect() {
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    const ws = new WebSocket(`${proto}://${location.host}/api/v2/ws`);
    ws.binaryType = 'arraybuffer';
    this.ws = ws;
    useApp.getState().set({ status: 'connecting' });

    ws.onopen = () => {
      this.retry = 0;
      this.send({ type: 'hello', protocol: PROTOCOL_VERSION, client: 'rsdr-web', codecs: ['opus'], lang: currentLang() });
      const { audioOn, nr, nrDb } = useApp.getState();
      if (nr !== 'off') this.send({ type: 'set_noise_reduction', db: nrDb, auto: nr === 'auto' });
      if (audioOn) this.send({ type: 'audio', enabled: true });
      useApp.getState().set({ status: 'open', error: null });
    };
    ws.onmessage = (ev) => {
      if (typeof ev.data === 'string') {
        this.received.total += ev.data.length;
        this.onText(JSON.parse(ev.data) as ServerMessage);
      } else {
        const data = new Uint8Array(ev.data as ArrayBuffer);
        this.received.total += data.length;
        if (data[0] === FrameKind.Audio) this.received.audio += data.length;
        this.onBinary(data);
      }
    };
    ws.onclose = () => {
      const { image, calls, goodbye, locked, set } = useApp.getState();
      iqRecorder.end();
      // La imagen a medio recibir ya no va a terminar; si se guardó, está en la lista al reabrir.
      set({
        status: 'closed',
        idleEnds: null,
        smeterDb: null,
        rds: null,
        image: image?.done ? image : null,
        signal: null,
        rewind: null,
        others: null,
        voiceSlot: null,
        calls: calls.map((c) => (c.end === null ? { ...c, end: Date.now() } : c)),
      });
      if (goodbye || locked) return;
      const delay = Math.min(10_000, 500 * 2 ** this.retry++);
      setTimeout(() => this.connect(), delay);
    };
  }

  /** Al pasar a otra página el navegador puede guardar esta, con la conexión abierta: se contaría como
   *  alguien escuchando. Si se vuelve atrás, conecta de nuevo como en cualquier corte. */
  leave() {
    this.ws?.close();
  }

  /** Vuelve a entrar después de que el servidor cerró la conexión. */
  comeBack() {
    useApp.getState().set({ goodbye: null, opens: null, locked: false });
    this.connect();
  }

  closeGreeting() {
    const { greeting, set } = useApp.getState();
    if (greeting) localStorage.setItem(GREETING, greeting);
    set({ greeting: null });
  }

  send(msg: ClientMessage) {
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(JSON.stringify(msg));
  }

  onRow(fn: RowListener): () => void {
    this.rowListeners.add(fn);
    return () => this.rowListeners.delete(fn);
  }

  /** Filas de la cascada del audio (modos digitales): de 0 a 6 kHz, 0 a 255 entre −130 y −10 dBFS. */
  onAudioRow(fn: RowListener): () => void {
    this.audioRowListeners.add(fn);
    return () => this.audioRowListeners.delete(fn);
  }

  // --- Acciones de la interfaz ---

  /** Pasa a otro perfil y, cuando el servidor lo confirma, sintoniza ahí. */
  tuneInProfile(receiver: string, profile: number, freq: number, mode: ModeName) {
    this.pending = { receiver, profile, freq, mode, until: Date.now() + 10_000 };
    this.send({ type: 'select_profile', receiver, profile });
  }

  private tunePending() {
    const p = this.pending;
    const { rx } = useApp.getState();
    if (!p || !rx) return;
    if (Date.now() > p.until) this.pending = null;
    else if (rx.receiver === p.receiver && rx.profile === p.profile) {
      this.pending = null;
      this.tune(p.freq - rx.center_hz, p.mode);
    }
  }

  tune(offset: number, mode?: ModeName, lowCut?: number, highCut?: number) {
    const s = useApp.getState();
    const m = mode ?? s.mode;
    if (m !== s.mode) this.releaseFilter();
    // Respuesta inmediata en pantalla; el servidor confirma con demod_state.
    s.set({ tunedOffset: offset, mode: m });
    this.send({ type: 'tune', offset_hz: Math.round(offset), mode: m, low_cut: lowCut, high_cut: highCut });
  }

  /** Mueve los bordes del filtro. Se puede llamar en cada movimiento de un arrastre. */
  setFilter(lowCut: number, highCut: number) {
    const s = useApp.getState();
    if (lowCut === s.lowCut && highCut === s.highCut) return;
    s.set({ lowCut, highCut });
    this.filterSend ??= setTimeout(() => {
      this.filterSend = null;
      const { tunedOffset, mode, lowCut, highCut } = useApp.getState();
      this.tune(tunedOffset, mode, lowCut, highCut);
    }, 50);
    // Las respuestas a pasos anteriores no deben hacer saltar el filtro hacia atrás.
    if (this.filterHold) clearTimeout(this.filterHold);
    this.filterHold = setTimeout(() => {
      const held = this.heldFilter;
      this.releaseFilter();
      if (held) useApp.getState().set(held);
    }, 500);
  }

  private releaseFilter() {
    if (this.filterSend) clearTimeout(this.filterSend);
    if (this.filterHold) clearTimeout(this.filterHold);
    this.filterSend = this.filterHold = this.heldFilter = null;
  }

  setSquelch(db: number | null) {
    this.measuring = false;
    if (db !== null) this.manualSquelch = db;
    useApp.getState().set({ squelchDb: db, squelchAuto: false });
    this.send({ type: 'set_squelch', db, auto: false });
  }

  setSquelchAuto() {
    this.measuring = false;
    useApp.getState().set({ squelchAuto: true });
    this.send({ type: 'set_squelch', db: null, auto: true });
  }

  /** Apagado → manual → automático. A mano vuelve al último nivel que se puso; si no hubo, arranca
   *  apenas por encima del ruido: el automático lo mide y ahí se deja fijo. */
  nextSquelch() {
    const { squelchDb, squelchAuto } = useApp.getState();
    if (squelchAuto && !this.measuring) this.setSquelch(null);
    else if (squelchDb !== null || this.measuring) this.setSquelchAuto();
    else if (this.manualSquelch !== null) this.setSquelch(this.manualSquelch);
    else {
      this.setSquelchAuto();
      this.measuring = true;
    }
  }

  /** Con `remember`, queda para las próximas visitas. */
  setNoiseReduction(nr: Level, db = useApp.getState().nrDb, remember = true) {
    if (remember) {
      localStorage.setItem('rustysdr.nr', nr === 'manual' ? 'on' : nr);
      localStorage.setItem('rustysdr.nrDb', String(db));
    }
    const { nr: before, nrAutoDb, set } = useApp.getState();
    set({ nr, nrDb: db, nrAutoDb: before === 'auto' ? nrAutoDb : null });
    this.send({ type: 'set_noise_reduction', db: nr === 'off' ? null : db, auto: nr === 'auto' });
  }

  /** Vuelve atrás esos segundos; `null` = en vivo. */
  /** Graba el IQ crudo alrededor de lo sintonizado. */
  recordIq(khz: number) {
    const { rx, tunedOffset } = useApp.getState();
    if (!rx) return;
    const freq = rx.center_hz + tunedOffset;
    iqRecorder.prepare(freq, khz);
    this.send({ type: 'iq', freq, rate: khz * 1000 });
  }

  stopIq() {
    this.send({ type: 'iq', freq: 0, rate: null });
    iqRecorder.end();
  }

  rewind(seconds: number | null) {
    const { rewind, image, calls, set } = useApp.getState();
    if (!rewind) return;
    const delay = seconds !== null && seconds >= 2 ? Math.min(seconds, rewind.available) : null;
    // Lo que estaba llegando se corta: viene otra parte de la señal.
    set({
      rewind: { ...rewind, delay },
      image: image?.done ? image : null,
      signal: null,
      calls: calls.map((c) => (c.end === null ? { ...c, end: Date.now() } : c)),
    });
    this.send({ type: 'rewind', seconds: delay });
  }

  setVoiceSlot(slot: number | null) {
    useApp.getState().set({ voiceSlot: slot });
    this.send({ type: 'voice_slot', slot });
  }

  async setAudio(on: boolean) {
    useApp.getState().set({ audioOn: on });
    if (on) {
      await audioPlayer.start(this.audioRate);
      this.send({ type: 'audio', enabled: true });
    } else {
      this.send({ type: 'audio', enabled: false });
      await audioPlayer.stop();
      useApp.getState().set({ smeterDb: null, rds: null });
    }
  }

  /** Se pide en cada conexión: la región depende de la ubicación configurada. */
  private async loadBandplan() {
    try {
      const r = await fetch('/api/v2/bandplan');
      if (r.ok) useApp.getState().set({ bandplan: (await r.json()) as Bandplan });
    } catch {
      // Sin bandas ni bookmarks se puede escuchar igual.
    }
  }

  private onText(msg: ServerMessage) {
    const app = useApp.getState();
    switch (msg.type) {
      case 'welcome':
        app.set({
          serverName: msg.name,
          version: msg.version,
          receivers: msg.receivers,
          modes: msg.modes,
          chat: msg.chat,
          recordFormat: msg.record_format,
          iqKhz: msg.iq_khz,
          station: msg.station,
          profileChange: msg.profile_change,
          lightWaterfall: msg.light_waterfall,
          greeting: msg.greeting !== null && msg.greeting !== localStorage.getItem(GREETING) ? msg.greeting : null,
        });
        document.title = `${msg.name} · RustySDR`;
        void this.loadBandplan();
        void loadBookmarks();
        break;
      case 'receiver_state': {
        const { type: _t, ...rx } = msg;
        // Al cambiar de perfil, el contraste automático sigue lo que pide el perfil.
        const changed = !app.rx || app.rx.receiver !== rx.receiver || app.rx.profile !== rx.profile;
        // Un nivel puesto a mano en otra banda no sirve en esta.
        if (changed) this.manualSquelch = null;
        app.set(changed ? { rx, wfAuto: rx.waterfall_auto } : { rx });
        break;
      }
      case 'demod_state': {
        const filter = { lowCut: msg.low_cut, highCut: msg.high_cut };
        if (msg.mode !== app.mode) this.releaseFilter();
        if (this.filterHold) this.heldFilter = filter;
        if (!msg.squelch_auto && msg.squelch_db !== null) this.manualSquelch = msg.squelch_db;
        app.set({
          mode: msg.mode,
          tunedOffset: msg.offset_hz,
          squelchDb: msg.squelch_db,
          squelchAuto: msg.squelch_auto,
          ...(this.filterHold ? {} : filter),
        });
        this.tunePending();
        break;
      }
      case 'audio_format':
        this.audioRate = msg.sample_rate;
        if (msg.codec === 'opus') opusPlayer.start(msg.sample_rate);
        if (app.audioOn && audioPlayer.sampleRate !== msg.sample_rate) void audioPlayer.start(msg.sample_rate);
        break;
      case 'smeter':
        app.set({ smeterDb: msg.db });
        break;
      case 'squelch':
        if (this.measuring) this.setSquelch(msg.db);
        else if (app.squelchAuto) app.set({ squelchDb: msg.db });
        break;
      case 'rewind':
        app.set({ rewind: { available: msg.available, delay: msg.delay } });
        break;
      case 'iq_start':
        iqRecorder.begin(msg.freq, msg.rate, msg.time);
        break;
      case 'iq_end':
        iqRecorder.end();
        app.set({ error: msg.message });
        break;
      case 'noise_reduction':
        app.set({ nrAutoDb: msg.db });
        break;
      case 'error':
        app.set({ error: msg.message });
        break;
      case 'decoded': {
        const { type: _t, ...d } = msg;
        // De cada avión llega todo lo que se sabe: alcanza con lo último. Lo mismo con lo leído en
        // cada frecuencia por un skimmer.
        const skimmer = d.mode === 'cwskimmer' || d.mode === 'rttyskimmer';
        const same = (o: typeof d) =>
          o.mode === d.mode && (skimmer ? Math.abs(o.freq - d.freq) < 30 : o.callsign === d.callsign);
        const known = d.adsb || d.sonde || skimmer ? app.decoded.filter((o) => !same(o)) : app.decoded;
        const list = known.length >= MAX_DECODED ? known.slice(-MAX_DECODED + 1) : known;
        app.set({ decoded: [...list, d] });
        break;
      }
      case 'decoded_text': {
        const all = (app.texts[msg.mode] ?? '') + msg.text;
        app.set({ texts: { ...app.texts, [msg.mode]: all.slice(-MAX_TEXT) } });
        break;
      }
      case 'call': {
        const { type: _t, ...call } = msg;
        // El número vuelve a empezar si se reinicia el servidor: por eso también el comienzo.
        const same = (c: CallInfo) => c.id === call.id && c.start === call.start;
        app.set({
          calls: app.calls.some(same)
            ? app.calls.map((c) => (same(c) ? call : c))
            : [call, ...app.calls].slice(0, MAX_CALLS),
        });
        break;
      }
      case 'rds':
        // Uno que venía en camino cuando se apagó el audio ya no vale.
        app.set({ rds: app.audioOn ? msg.station : null });
        break;
      case 'signal':
        app.set({ signal: { mode: msg.mode, on: msg.on, color: msg.color, cell: msg.cell } });
        break;
      case 'image_start':
        liveImage.start(msg.id, msg.width, msg.height);
        app.set({ image: { format: msg.format, height: msg.height, rows: 0, done: false, saved: false } });
        break;
      case 'image_end': {
        const info = msg.image;
        if (info) liveImage.finish(msg.id, info);
        app.set({
          image: app.image && { ...app.image, done: true, saved: info !== null },
          images: info ? [info, ...app.images.filter((i) => i.file !== info.file)] : app.images,
        });
        break;
      }
      case 'decoder_status':
        app.set({ decoder: { mode: msg.mode, problem: msg.problem, voice: msg.voice } });
        break;
      case 'chat': {
        const { type: _t, ...line } = msg;
        if (app.chat) app.set({ chat: [...app.chat, line].slice(-MAX_CHAT) });
        if (line.notice) app.set({ announcement: line.text });
        break;
      }
      case 'tuned':
        app.set({ others: msg.others });
        break;
      case 'idle':
        app.set({ idleEnds: Date.now() + msg.seconds * 1000 });
        break;
      case 'goodbye':
        app.set({ goodbye: msg.message, opens: msg.opens, idleEnds: null });
        break;
      case 'locked':
        app.set({ locked: true });
        break;
      case 'closing':
        app.set({ announcement: t().access.closing(clock(Date.now() + msg.seconds * 1000)) });
        break;
      case 'pong':
        break;
    }
  }

  private onBinary(data: Uint8Array) {
    if (data.length < FRAME_HEADER_LEN) return;
    const payload = data.subarray(FRAME_HEADER_LEN);
    if (data[0] === FrameKind.Waterfall) {
      const row = data[1] === WaterfallFlags.Reduced ? expandRow(payload) : payload;
      for (const fn of this.rowListeners) fn(row);
    } else if (data[0] === FrameKind.Audio) {
      const codec = data[1];
      const samples =
        codec === AudioFlags.Opus
          ? opusPlayer.decode(payload)
          : codec === AudioFlags.Adpcm
            ? decodeAdpcm(payload)
            : decodePcm16(payload);
      if (!samples) return;
      recorder.push(samples, this.audioRate);
      audioPlayer.push(samples);
    } else if (data[0] === FrameKind.Iq) {
      iqRecorder.push(payload, data[1] === 1);
    } else if (data[0] === FrameKind.SecondaryWaterfall) {
      for (const fn of this.audioRowListeners) fn(payload);
    } else if (data[0] === FrameKind.Image) {
      const rows = liveImage.rows(data[2] | (data[3] << 8), payload);
      const { image, set } = useApp.getState();
      if (rows && image) set({ image: { ...image, rows } });
    }
  }
}

export const connection = new Connection();

// Los avisos y errores del servidor vienen en el idioma elegido.
useLang.subscribe((s, prev) => {
  if (s.lang !== prev.lang) connection.send({ type: 'set_lang', lang: s.lang });
});
