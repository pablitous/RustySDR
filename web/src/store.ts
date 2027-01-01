import { create } from 'zustand';
import type { RecordFormat } from './encoders';
import { tuningStep } from './tuning';
import type { Bandplan, Bookmark, CallInfo, CellInfo, ChatLine, CallModeName, Decoded, DigitalMode, ImageInfo, ModeInfo, ModeName, ProfileChange, RdsInfo, ReceiverInfo, ReceiverState, Rewind, Station, Tuned } from './protocol';

/** Letras que se guardan de cada modo de texto. */
export const MAX_TEXT = 20_000;

/** Mensajes decodificados que se guardan en pantalla. */
export const MAX_DECODED = 500;

/** Llamadas de radio digital que se guardan. */
export const MAX_CALLS = 300;

export type ConnectionStatus = 'connecting' | 'open' | 'closed';

/** Cómo está un control que se apaga, se pone a mano o se ajusta solo (squelch y reducción de ruido). */
export type Level = 'off' | 'manual' | 'auto';

export interface AppStore {
  status: ConnectionStatus;
  serverName: string;
  version: string;
  receivers: ReceiverInfo[];
  modes: ModeInfo[];
  rx: ReceiverState | null;
  // Demodulación (lo que confirmó el servidor)
  mode: ModeName;
  tunedOffset: number;
  lowCut: number;
  highCut: number;
  squelchDb: number | null;
  squelchAuto: boolean;
  /** Reducción de ruido y cuántos dB baja (se recuerda en este navegador). */
  nr: Level;
  /** El nivel puesto a mano, aunque ahora esté apagada o en automático. */
  nrDb: number;
  /** El que eligió el automático; `null` si todavía no se sabe. */
  nrAutoDb: number | null;
  // Zoom de la cascada (1 = toda la banda) y centro de la vista (Hz respecto del centro)
  zoom: number;
  viewCenter: number;
  /** Bandas y bookmarks de la región; `null` hasta que llegan. */
  bandplan: Bandplan | null;
  /** Bookmarks personales, y quién inició sesión (`null` = nadie). */
  bookmarks: Bookmark[];
  user: string | null;
  /** Qué partes se muestran (se recuerda en este navegador). */
  showSpectrum: boolean;
  showBands: boolean;
  /** Emisoras de onda corta al aire (EiBi). */
  showStations: boolean;
  showMarks: boolean;
  /** Qué escuchan los demás. */
  showOthers: boolean;
  /** Panel de estado (estadísticas de la conexión y del servidor). */
  showStatus: boolean;
  /** Ahorro de datos: la cascada llega con el detalle justo para la pantalla. */
  dataSaver: boolean;
  /** Contraste automático de la cascada. */
  wfAuto: boolean;
  // Audio
  audioOn: boolean;
  volume: number;
  muted: boolean;
  smeterDb: number | null;
  /** Datos de la FM comercial que se escucha; `null` si no manda o todavía no llegaron. */
  rds: RdsInfo | null;
  // Modos digitales
  decoded: Decoded[];
  /** Texto corrido recibido en cada modo que lo da (RTTY). */
  texts: Partial<Record<DigitalMode, string>>;
  /** Llamadas de radio digital, la más nueva primero. */
  calls: CallInfo[];
  /** Señal de radio digital a la vista, y su código de color si tiene. */
  signal: { mode: CallModeName; on: boolean; color: number | null; cell: CellInfo | null } | null;
  /** Imagen que está llegando, o la última que llegó (los puntos están en `liveImage`). El alto es 0
   *  si no se sabe hasta el final (fax). */
  image: { format: string; height: number; rows: number; done: boolean; saved: boolean } | null;
  /** Imágenes guardadas en el servidor, la más nueva primero. */
  images: ImageInfo[];
  decoder: { mode: DigitalMode | null; problem: string | null; voice: boolean };
  /** Canal de tiempo elegido para escuchar la voz digital (`null` = el que hable). */
  voiceSlot: number | null;
  /** Panel de mensajes abierto (se recuerda en este navegador). */
  panelOpen: boolean;
  /** Paso de sintonía elegido a mano (Hz); `null` = el del perfil o del modo. */
  stepOverride: number | null;
  /** `null` si está apagado en la configuración. */
  rewind: Rewind | null;
  error: string | null;
  /** Mensajes del chat; `null` si está apagado. */
  chat: ChatLine[] | null;
  /** Qué escuchan los demás en este receptor; `null` si está apagado en la configuración. */
  others: Tuned[] | null;
  /** Formato de las grabaciones, según la configuración del servidor. */
  recordFormat: RecordFormat;
  /** Ancho máximo del IQ crudo que se puede bajar (kHz); 0 = no se puede. */
  iqKhz: number;
  station: Station | null;
  /** Último aviso de la administración, hasta que se cierra. */
  announcement: string | null;
  /** Por qué el servidor cerró la conexión: no se vuelve a conectar solo. */
  goodbye: string | null;
  /** Fuera del horario de visitas: cuándo abre (ms). */
  opens: number | null;
  /** Hace falta la contraseña para escuchar. */
  locked: boolean;
  /** Mensaje de bienvenida, hasta que se cierra. */
  greeting: string | null;
  profileChange: ProfileChange;
  /** El servidor manda la cascada reducida: hay que decirle siempre qué parte se ve. */
  lightWaterfall: boolean;
  /** Cuándo se cierra la visita por inactividad, si nadie toca nada (ms). */
  idleEnds: number | null;
  set: (patch: Partial<AppStore>) => void;
}

const savedLevel = (v: string | null): Level => (v === 'auto' ? 'auto' : v === 'on' ? 'manual' : 'off');

export const useApp = create<AppStore>((set) => ({
  status: 'connecting',
  serverName: '',
  version: '',
  receivers: [],
  modes: [],
  rx: null,
  mode: 'nfm',
  tunedOffset: 0,
  lowCut: -6000,
  highCut: 6000,
  squelchDb: null,
  squelchAuto: false,
  nr: savedLevel(localStorage.getItem('rustysdr.nr')),
  nrDb: Number(localStorage.getItem('rustysdr.nrDb')) || 15,
  nrAutoDb: null,
  zoom: 1,
  viewCenter: 0,
  bandplan: null,
  bookmarks: [],
  user: null,
  showSpectrum: localStorage.getItem('rustysdr.spectrum') !== 'off',
  showStations: localStorage.getItem('rustysdr.stations') === 'on',
  showBands: localStorage.getItem('rustysdr.bands') !== 'off',
  showMarks: localStorage.getItem('rustysdr.marks') !== 'off',
  showOthers: localStorage.getItem('rustysdr.others') !== 'off',
  showStatus: localStorage.getItem('rustysdr.status') === 'on',
  // En el celular viene prendido, porque suele estar con datos móviles.
  dataSaver:
    (localStorage.getItem('rustysdr.saver') ?? (matchMedia('(max-width: 640px), (max-height: 500px)').matches ? 'on' : 'off')) ===
    'on',
  wfAuto: false,
  audioOn: false,
  volume: 0.8,
  muted: false,
  smeterDb: null,
  rds: null,
  decoded: [],
  texts: {},
  calls: [],
  signal: null,
  image: null,
  images: [],
  decoder: { mode: null, problem: null, voice: false },
  voiceSlot: null,
  panelOpen: localStorage.getItem('rustysdr.panel') !== 'closed',
  stepOverride: Number(localStorage.getItem('rustysdr.step')) || null,
  rewind: null,
  error: null,
  chat: null,
  others: null,
  recordFormat: 'wav',
  iqKhz: 0,
  station: null,
  announcement: null,
  goodbye: null,
  opens: null,
  locked: false,
  greeting: null,
  profileChange: 'everyone',
  lightWaterfall: false,
  idleEnds: null,
  set: (patch) => set(patch),
}));

/** Con qué nombre se recuerda cada parte que se muestra u oculta. */
const VISIBLE_KEYS = {
  showSpectrum: 'rustysdr.spectrum',
  showBands: 'rustysdr.bands',
  showMarks: 'rustysdr.marks',
  showStations: 'rustysdr.stations',
  showOthers: 'rustysdr.others',
  showStatus: 'rustysdr.status',
} as const;

/** Muestra u oculta partes de la pantalla, y lo recuerda en este navegador. Solo lo que se cambia: lo
 *  demás puede venir de un enlace, que vale para esa visita. */
export function setVisible(patch: Partial<Pick<AppStore, keyof typeof VISIBLE_KEYS>>) {
  useApp.getState().set(patch);
  for (const [k, on] of Object.entries(patch)) localStorage.setItem(VISIBLE_KEYS[k as keyof typeof VISIBLE_KEYS], on ? 'on' : 'off');
}

export function setDataSaver(on: boolean) {
  localStorage.setItem('rustysdr.saver', on ? 'on' : 'off');
  useApp.getState().set({ dataSaver: on });
}

/** Paso de sintonía actual: el elegido a mano, el del perfil o el del modo. */
export function currentStep(s: Pick<AppStore, 'mode' | 'rx' | 'receivers' | 'stepOverride'>): number {
  if (s.stepOverride) return s.stepOverride;
  return autoStep(s);
}

/** Paso automático: el del perfil elegido o el del modo. */
export function autoStep(s: Pick<AppStore, 'mode' | 'rx' | 'receivers'>): number {
  const profile = s.rx ? s.receivers.find((r) => r.id === s.rx!.receiver)?.profiles[s.rx.profile] : undefined;
  return tuningStep(s.mode, profile?.tuning_step);
}
