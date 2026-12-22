import { useEffect, useRef, useState } from 'react';
import { useLang, useT } from '../i18n';
import { buildLink } from '../link';
import { useApp } from '../store';
import { useTheme } from '../theme';
import { Icon } from './Icon';

/** Botón y panel para compartir un enlace a lo que se está viendo. */
export function Share() {
  const t = useT();
  const [open, setOpen] = useState(false);
  const connected = useApp((s) => s.rx !== null);
  const close = () => setOpen(false);
  return (
    <div className="share">
      <button
        className={`chip ${open ? 'active' : ''}`}
        disabled={!connected}
        aria-expanded={open}
        aria-label={t.link.share}
        title={t.link.share}
        onClick={() => setOpen(!open)}
      >
        <Icon name="share" />
      </button>
      {open && (
        <>
          <div className="popover-backdrop" onClick={close} />
          <div className="popover" role="dialog" aria-label={t.link.share} onKeyDown={(e) => e.key === 'Escape' && close()}>
            <Panel />
          </div>
        </>
      )}
    </div>
  );
}

function Panel() {
  const t = useT();
  const [full, setFull] = useState(true);
  const [copied, setCopied] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  // El enlace sigue a lo que se cambie con el panel abierto.
  useApp();
  useTheme();
  useLang();
  const link = buildLink(full);
  useEffect(() => setCopied(false), [link]);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(link);
    } catch {
      // Sin HTTPS el navegador no da acceso al portapapeles: queda la forma vieja.
      field.current?.select();
      if (!document.execCommand('copy')) return;
    }
    setCopied(true);
  };
  const local = ['localhost', '127.0.0.1', '[::1]', 'tauri.localhost'].includes(location.hostname);

  return (
    <>
      <div className="share-kind" role="radiogroup" aria-label={t.link.share}>
        {[true, false].map((all) => (
          <label key={String(all)} className="check">
            <input type="radio" name="share-kind" checked={full === all} onChange={() => setFull(all)} />
            <span>
              {all ? t.link.full : t.link.tuning}
              <small>{all ? t.link.fullHint : t.link.tuningHint}</small>
            </span>
          </label>
        ))}
      </div>
      <input ref={field} readOnly value={link} aria-label={t.link.address} onFocus={(e) => e.target.select()} />
      <div className="actions">
        <button className="play" autoFocus onClick={() => void copy()}>
          <span role="status">{copied ? t.link.copied : t.link.copy}</span>
        </button>
        {'share' in navigator && (
          <button
            className="chip"
            // Si se cierra el menú del teléfono sin elegir nada, no pasó nada.
            onClick={() => void navigator.share({ title: document.title, url: link }).catch(() => {})}
          >
            {t.link.send}
          </button>
        )}
      </div>
      {local && <p className="hint">{t.link.local}</p>}
    </>
  );
}
