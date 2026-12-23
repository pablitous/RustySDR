import { useEffect, useState } from 'react';
import { goTo } from '../bookmarks';
import { connection } from '../connection';
import { formatMHz } from '../format';
import { type Dict, useT } from '../i18n';
import type { CallInfo, CellInfo, DigitalMode } from '../protocol';
import { useApp } from '../store';
import { MODE_LABELS } from '../tuning';

const utc = (ms: number) => new Date(ms).toISOString().slice(11, 19);

const length = (ms: number) => {
  const s = Math.max(0, Math.round(ms / 1000));
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
};

const who = (c: CallInfo, t: Dict) => c.alias ?? c.from ?? t.calls.unknown;

const target = (c: CallInfo, t: Dict) =>
  c.to === null ? (c.mode !== 'dmr' && c.from ? t.calls.everyone : '') : c.group ? t.calls.group(c.to) : t.calls.direct(c.to);

/** El número que distingue a las redes que comparten la frecuencia: cada protocolo lo llama a su modo. */
const color = (mode: DigitalMode, code: number, t: Dict) =>
  mode === 'm17'
    ? `CAN ${code}`
    : mode.startsWith('nxdn')
      ? `RAN ${code}`
      : mode === 'p25'
        ? `NAC ${code.toString(16).toUpperCase().padStart(3, '0')}`
        : t.calls.color(code);

/** Radio digital: quién habla (en DMR, en cada canal de tiempo) y, abajo, las llamadas anteriores. */
export function CallPanel() {
  const mode = useApp((s) => s.mode) as DigitalMode;
  const all = useApp((s) => s.calls);
  const signal = useApp((s) => s.signal);
  const dial = useApp((s) => (s.rx ? s.rx.center_hz + s.tunedOffset : 0));
  const decoder = useApp((s) => s.decoder);
  const audioOn = useApp((s) => s.audioOn);
  const chosen = useApp((s) => s.voiceSlot);
  const set = useApp((s) => s.set);
  const t = useT();
  const calls = all.filter((c) => c.mode === mode);
  const active = calls.filter((c) => c.end === null);
  const heard = signal?.mode === mode && signal.on;

  // Para que corra la duración de las que siguen.
  const [now, setNow] = useState(() => Date.now());
  const running = active.length > 0;
  useEffect(() => {
    if (!running) return;
    setNow(Date.now());
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [running]);

  // En DMR y TETRA hay una por canal de tiempo, salvo en directo. En los demás, primero la que se oye acá, y si no, una
  // de las que la red mandó a otro canal.
  const slots = mode === 'dmr' ? [1, 2] : mode === 'tetra' ? [1, 2, 3, 4] : null;
  const here = active.filter((c) => c.channel === null);
  const single = slots ? here.find((c) => c.slot === null) : (here[0] ?? active[0]);
  const cell = heard ? signal.cell : null;

  return (
    <aside className="decoded" aria-label={t.calls.label}>
      <header className="decoded-head">
        <div>
          <strong>{MODE_LABELS[mode]}</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
          <div className="muted small">{!heard ? t.calls.noSignal : signal.color === null ? t.calls.signal : color(mode, signal.color, t)}</div>
        </div>
        <div className="decoded-actions">
          <button
            className="chip"
            onClick={() => set({ calls: all.filter((c) => c.mode !== mode || c.end === null) })}
            disabled={calls.length === active.length}
          >
            {t.common.clear}
          </button>
        </div>
      </header>
      {decoder.problem && decoder.mode === mode && (
        <div className="decoded-problem" role="alert">
          {decoder.problem}
        </div>
      )}
      {cell && <Cell cell={cell} dial={dial} t={t} />}
      <div className={`call-slots ${mode === 'tetra' ? 'four' : ''}`} aria-live="polite">
        {single || !slots ? (
          <Slot name={slots ? t.calls.simplex : t.calls.onAir} call={single} now={now} t={t} />
        ) : (
          slots.map((n) => (
            <Slot
              key={n}
              name={t.calls.slot(n)}
              call={here.find((c) => c.slot === n)}
              now={now}
              t={t}
              // Sin voz no hay nada que elegir.
              chosen={decoder.voice ? chosen === n : undefined}
              onChoose={() => connection.setVoiceSlot(chosen === n ? null : n)}
            />
          ))
        )}
      </div>
      <div className="decoded-list">
        {calls.length === 0 ? (
          <p className="muted empty">{mode === 'tetra' ? t.calls.tetra : t.calls.listening(decoder.voice, audioOn)}</p>
        ) : (
          <ul className="aprs-list">
            {calls.map((c) => (
              <li key={`${c.id}-${c.start}`} className="aprs">
                <div className="aprs-line">
                  <span className="num muted">{utc(c.start)}</span>
                  <b>{who(c, t)}</b>
                  <span>{target(c, t)}</span>
                  <Badges c={c} t={t} />
                  <span className="right muted small">{length((c.end ?? now) - c.start)}</span>
                </div>
                {c.message && <div className="aprs-text call">{c.message}</div>}
                <div className="aprs-detail call">
                  {[
                    c.alias && c.from,
                    c.status !== null && t.calls.status(c.status),
                    c.via && (mode === 'p25' || mode === 'tetra' ? t.calls.network(c.via) : t.calls.via(c.via)),
                    formatMHz(c.freq),
                    c.slot && t.calls.slot(c.slot),
                    c.color !== null && color(mode, c.color, t),
                    c.channel !== null && c.channel_freq === null && t.calls.channel(c.channel),
                  ]
                    .filter(Boolean)
                    .join(' · ')}
                  {c.channel_freq !== null && (
                    <button className="chip" title={t.calls.movedToTitle} onClick={() => goTo({ freq_hz: c.channel_freq!, mode })}>
                      {t.calls.movedTo(formatMHz(c.channel_freq))}
                    </button>
                  )}
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}

/** De qué red y zona es lo que se oye, y sus antenas vecinas (TETRA). */
function Cell({ cell, dial, t }: { cell: CellInfo; dial: number; t: Dict }) {
  const tune = (hz: number) => (
    <button key={hz} className="chip num" title={t.calls.movedToTitle} onClick={() => goTo({ freq_hz: hz, mode: 'tetra' })}>
      {formatMHz(hz)}
    </button>
  );
  const network = `${String(cell.mcc).padStart(3, '0')}-${cell.mnc}`;
  return (
    <div className="call-cell small">
      <div>
        {t.calls.network(network)}
        {cell.area !== null && ` · ${t.calls.area(cell.area)}`}
      </div>
      {cell.freq !== null && Math.abs(cell.freq - dial) >= 12_500 && (
        <div>
          <span className="muted">{t.calls.control}</span> {tune(cell.freq)}
        </div>
      )}
      {cell.neighbors.length > 0 && (
        <div>
          <span className="muted">{t.calls.neighbors}</span> {cell.neighbors.map(tune)}
        </div>
      )}
    </div>
  );
}

function Slot(p: {
  name: string;
  call?: CallInfo;
  now: number;
  t: Dict;
  /** Es el único que se escucha; `undefined` si no se puede elegir. */
  chosen?: boolean;
  onChoose?: () => void;
}) {
  const { name, call, now, t, chosen } = p;
  return (
    <div className={`call-slot ${call ? 'on' : ''}`}>
      <div className="call-slot-head">
        <span className="muted small">{name}</span>
        {chosen !== undefined && (
          <button className={`chip ${chosen ? 'active' : ''}`} aria-pressed={chosen} title={t.calls.onlyTitle} onClick={p.onChoose}>
            {t.calls.only}
          </button>
        )}
      </div>
      {call ? (
        <>
          <b>{who(call, t)}</b>
          <span>{target(call, t)}</span>
          {call.message && <span>{call.message}</span>}
          <span className="muted small">
            {length(now - call.start)}
            <Badges c={call} t={t} />
          </span>
        </>
      ) : (
        <span className="muted">{t.calls.free}</span>
      )}
    </div>
  );
}

function Badges({ c, t }: { c: CallInfo; t: Dict }) {
  return (
    <>
      {c.kind === 'data' && <span className="badge">{t.calls.data}</span>}
      {c.encrypted && <span className="badge">{t.calls.encrypted}</span>}
      {c.emergency && <span className="badge bad">{t.calls.emergency}</span>}
    </>
  );
}
