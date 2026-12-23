import type { ReactNode } from 'react';
import { Icon } from '../components/Icon';
import { LangSelect } from '../components/LangSelect';
import { useT } from '../i18n';
import './pages.css';

/** Encabezado de las páginas que acompañan al receptor. */
export function PageHead({ title, children }: { title: string; children?: ReactNode }) {
  const t = useT();
  return (
    <header className="page-head">
      <a className="chip" href="/" title={t.settings.back}>
        <Icon name="left" size={14} /> {t.map.receiverLink}
      </a>
      <h1>{title}</h1>
      {children}
      <LangSelect />
    </header>
  );
}
