// Grabaciones guardadas en el servidor.
import type { ModeName } from './protocol';
import { call } from './settings/api';

export interface Recording {
  file: string;
  /** Cuándo empieza, ms desde 1970. */
  time: number;
  freq: number;
  mode: ModeName;
  name: string;
  seconds: number;
  bytes: number;
}

export interface RecordingTask {
  receiver: string;
  name: string;
  freq: number;
  mode: ModeName;
  state: 'recording' | 'listening' | 'waiting' | 'scheduled';
  /** La vez en curso o la próxima, ms desde 1970; `null` = siempre. */
  from: number | null;
  to: number | null;
}

export interface Recordings {
  recordings: Recording[];
  used_bytes: number;
  /** 0 = sin límite. */
  max_mb: number;
  can_delete: boolean;
  tasks: RecordingTask[];
}

const URL = '/api/v2/recordings';

export const listRecordings = () => call<Recordings>('GET', URL);
export const removeRecordings = (files: string[]) => call<unknown>('DELETE', URL, { files });
export const recordingUrl = (r: Recording) => `${URL}/${encodeURIComponent(r.file)}`;
