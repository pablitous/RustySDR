import { useEffect, useState } from 'react';
import { useT } from '../i18n';
import { useApp } from '../store';
import { Icon } from './Icon';

interface Offer {
  recordings: boolean;
  satellites: boolean;
  statistics: boolean;
}

/** Botón con las otras páginas, si hay alguna para mostrar. */
export function MoreLinks() {
  const t = useT();
  const status = useApp((s) => s.status);
  const [offer, setOffer] = useState<Offer | null>(null);
  const [open, setOpen] = useState(false);
  // Al volver a conectar pudo cambiar la configuración.
  useEffect(() => {
    if (status !== 'open') return;
    fetch('/api/v2/status')
      .then((r) => (r.ok ? (r.json() as Promise<Offer>) : null))
      .then(setOffer)
      .catch(() => setOffer(null));
  }, [status]);
  const links = [
    { id: 'recordings', show: offer?.recordings, icon: 'cassette', text: t.recordings.title },
    { id: 'satellites', show: offer?.satellites, icon: 'satellite', text: t.satellites.title },
    { id: 'statistics', show: offer?.statistics, icon: 'chart', text: t.statistics.title },
  ] as const;
  const shown = links.filter((l) => l.show);
  if (!shown.length) return null;
  const link = (l: (typeof shown)[number], className: string, size: number) => (
    <a key={l.id} className={className} href={`/${l.id}`} target={`rustysdr-${l.id}`} onClick={() => setOpen(false)}>
      <Icon name={l.icon} size={size} /> {l.text}
    </a>
  );
  return (
    <>
    <div className="more-links">
      <button
        className={`chip tool ${open ? 'active' : ''}`}
        aria-expanded={open}
        aria-label={t.top.more}
        title={t.top.moreTitle}
        onClick={() => setOpen(!open)}
      >
        <Icon name="more" /><span className="tool-text"> {t.top.more}</span>
      </button>
      {open && (
        <>
          <div className="popover-backdrop" onClick={() => setOpen(false)} />
          <nav className="popover" aria-label={t.top.more} onKeyDown={(e) => e.key === 'Escape' && setOpen(false)}>
            {shown.map((l) => link(l, 'chip', 20))}
          </nav>
        </>
      )}
    </div>
      {/* En el celular van sueltos en el menú. */}
      {shown.map((l) => link(l, 'chip tool menu-only', 16))}
    </>
  );
}
