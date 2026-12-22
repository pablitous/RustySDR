import { connection } from '../connection';
import { useT } from '../i18n';
import { useApp } from '../store';

/** El mensaje de bienvenida de quien administra el receptor. */
export function Greeting() {
  const t = useT();
  const text = useApp((s) => s.greeting);
  if (!text) return null;
  // Las posiciones impares son las direcciones web.
  const parts = text.split(/(https?:\/\/[^\s<>"]*[^\s<>".,;:!?)])/);
  const close = () => connection.closeGreeting();
  return (
    <div
      className="link-prompt greeting"
      role="dialog"
      aria-label={t.access.greeting}
      onKeyDown={(e) => e.key === 'Escape' && close()}
    >
      <p>
        {parts.map((p, i) =>
          i % 2 ? (
            <a key={i} href={p} target="_blank" rel="noopener noreferrer">
              {p}
            </a>
          ) : (
            p
          ),
        )}
      </p>
      <div className="actions">
        <button className="play" autoFocus onClick={close}>
          <span>{t.access.gotIt}</span>
        </button>
      </div>
    </div>
  );
}
