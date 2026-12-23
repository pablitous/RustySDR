import { useEffect, useRef, useState } from 'react';
import { connection } from '../connection';
import { useT } from '../i18n';
import { useApp } from '../store';
import { Icon } from './Icon';

const STEP = 15;

/** 75 → «1:15». */
const span = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s) % 60).padStart(2, '0')}`;

/** Vuelve atrás de a 15 segundos. */
export function RewindButton() {
  const t = useT();
  const rewind = useApp((s) => s.rewind);
  if (!rewind) return null;
  const { available, delay } = rewind;
  return (
    <button
      className={`chip rewind ${delay === null ? '' : 'active'}`}
      disabled={available < 3}
      title={available < 3 ? t.rewind.empty : t.rewind.back}
      aria-label={t.rewind.back}
      onClick={() => connection.rewind(Math.min(available, (delay ?? 0) + STEP))}
    >
      <Icon name="rewind" size={18} />
    </button>
  );
}

/** Qué momento se está oyendo, mientras no sea en vivo. */
export function RewindBar() {
  const t = useT();
  const rewind = useApp((s) => s.rewind);
  // Mientras se arrastra manda la barra: se pide al soltarla, o al quedarse quieta.
  const [held, setHeld] = useState<number | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const delay = rewind?.delay ?? null;
  if (!rewind || delay === null) return null;
  const shown = held ?? delay;
  const max = Math.max(Math.ceil(delay), rewind.available);
  const move = (seconds: number) => {
    setHeld(seconds);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => {
      setHeld(null);
      connection.rewind(seconds);
    }, 250);
  };
  const time = new Date(Date.now() - shown * 1000).toLocaleTimeString([], { hourCycle: 'h23' });
  return (
    <section className="rewind-bar" aria-label={t.rewind.title}>
      <strong>{t.rewind.behind}</strong>
      <input
        type="range"
        min={-max}
        max={0}
        step={1}
        value={-Math.round(shown)}
        aria-label={t.rewind.position}
        aria-valuetext={t.rewind.ago(span(shown))}
        onChange={(e) => move(-Number(e.target.value))}
      />
      <span className="value">
        {t.rewind.ago(span(shown))} <small>{time}</small>
      </span>
      <button className="chip" onClick={() => connection.rewind(null)}>
        {t.rewind.live}
      </button>
    </section>
  );
}
