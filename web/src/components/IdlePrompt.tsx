import { useEffect, useState } from 'react';
import { useT } from '../i18n';
import { useApp } from '../store';

/** Avisa que la visita se va a cerrar por inactividad. Lo saca un clic o una tecla (ver `activity.ts`). */
export function IdlePrompt() {
  const ends = useApp((s) => s.idleEnds);
  return ends === null ? null : <Countdown ends={ends} />;
}

function Countdown({ ends }: { ends: number }) {
  const t = useT();
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(id);
  }, []);
  // También en la pestaña, por si está escuchando mientras hace otra cosa.
  useEffect(() => {
    const before = document.title;
    document.title = t.idle.title;
    return () => {
      document.title = before;
    };
  }, [t]);
  return (
    <div className="link-prompt" role="alertdialog" aria-label={t.idle.title}>
      <p>
        <strong>{t.idle.title}</strong>
        <br />
        {t.idle.text(Math.max(0, Math.ceil((ends - now) / 1000)))}
      </p>
      <div className="actions">
        <button className="play" autoFocus>
          <span>{t.idle.stay}</span>
        </button>
      </div>
    </div>
  );
}
