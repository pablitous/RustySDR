import { useEffect, useState } from 'react';
import { MAX_BUFFER_S, audioPlayer } from '../audio';
import { connection } from '../connection';
import { useT } from '../i18n';
import type { ServerStats } from '../protocol';
import { useApp } from '../store';

interface Local {
  buffer: number;
  /** Muestras por segundo que salieron por el parlante. */
  output: number;
  /** Bits por segundo recibidos. */
  audio: number;
  network: number;
}

const kbps = (bits: number) => (bits >= 1e6 ? `${(bits / 1e6).toFixed(1)} Mbps` : `${Math.round(bits / 1e3)} kbps`);

/** Estadísticas de la conexión y del servidor, abajo a la izquierda. */
export function StatusPanel() {
  const show = useApp((s) => s.showStatus);
  return show ? <Stats /> : null;
}

function Stats() {
  const t = useT();
  const [local, setLocal] = useState<Local>({ buffer: 0, output: 0, audio: 0, network: 0 });
  const [server, setServer] = useState<ServerStats | null>(null);

  // Lo que se mide acá: diferencias entre contadores, una vez por segundo.
  useEffect(() => {
    const read = () => ({ at: performance.now(), played: audioPlayer.played, ...connection.received });
    let prev = read();
    const id = setInterval(() => {
      const now = read();
      const dt = (now.at - prev.at) / 1000;
      setLocal({
        buffer: audioPlayer.buffered,
        output: (now.played - prev.played) / dt,
        audio: ((now.audio - prev.audio) * 8) / dt,
        network: ((now.total - prev.total) * 8) / dt,
      });
      prev = now;
    }, 1000);
    return () => clearInterval(id);
  }, []);

  // CPU y clientes: los informa el servidor.
  useEffect(() => {
    let stopped = false;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      let next: ServerStats | null = null;
      try {
        const r = await fetch('/api/v2/stats');
        if (r.ok) next = (await r.json()) as ServerStats;
      } catch {
        // Sin servidor: se muestra «—» hasta que vuelva.
      }
      if (stopped) return;
      setServer(next);
      timer = setTimeout(() => void poll(), 2000);
    };
    void poll();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, []);

  const rate = audioPlayer.sampleRate;
  const cpu = server?.cpu_percent != null ? Math.round(server.cpu_percent) : null;
  const temp = server?.cpu_temp_c != null ? ` / ${Math.round(server.cpu_temp_c)} °C` : '';
  return (
    <div className="stats" role="group" aria-label={t.status.label}>
      <Stat name={t.status.buffer} value={`${local.buffer.toFixed(2)} s`} fill={local.buffer / MAX_BUFFER_S} />
      <Stat
        name={t.status.output}
        value={`${(local.output / 1000).toFixed(1)} ksps`}
        fill={rate ? local.output / rate : 0}
      />
      <Stat name={t.status.stream} value={kbps(local.audio)} fill={local.audio / 200e3} />
      <Stat name={t.status.network} value={kbps(local.network)} fill={local.network / 5e6} />
      <Stat
        name={t.status.cpu}
        value={cpu === null ? '—' : `${cpu} %${temp}`}
        fill={(cpu ?? 0) / 100}
        warn={(cpu ?? 0) >= 85}
      />
      <Stat name={t.status.clients} value={server ? String(server.clients) : '—'} />
    </div>
  );
}

function Stat({ name, value, fill, warn = false }: { name: string; value: string; fill?: number; warn?: boolean }) {
  return (
    <div className={`stat ${warn ? 'warn' : ''}`}>
      <div className="stat-head">
        <span className="stat-name">{name}</span>
        <span className="stat-value">{value}</span>
      </div>
      {fill !== undefined && (
        <div className="stat-bar">
          <div className="stat-fill" style={{ width: `${Math.max(0, Math.min(1, fill)) * 100}%` }} />
        </div>
      )}
    </div>
  );
}
