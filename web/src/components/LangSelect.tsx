import type { ReactNode } from 'react';
import { LANGS, type Lang, useLang, useT } from '../i18n';

/** Dibujadas, porque Windows no trae los emoji de las banderas. Miden 18 × 12. */
const FLAGS: Record<Lang, ReactNode> = {
  es: (
    <>
      <path fill="#aa151b" d="M0 0h18v12H0z" />
      <path fill="#f1bf00" d="M0 3h18v6H0z" />
    </>
  ),
  en: (
    <>
      <path fill="#012169" d="M0 0h18v12H0z" />
      <path stroke="#fff" strokeWidth="2.4" d="M0 0l18 12M18 0L0 12" />
      <path stroke="#c8102e" strokeWidth="1" d="M0 0l18 12M18 0L0 12" />
      <path stroke="#fff" strokeWidth="4" d="M9 0v12M0 6h18" />
      <path stroke="#c8102e" strokeWidth="2.2" d="M9 0v12M0 6h18" />
    </>
  ),
};

/** Selector del idioma de la interfaz (se recuerda en este navegador): la bandera y las iniciales. */
export function LangSelect() {
  const lang = useLang((s) => s.lang);
  const setLang = useLang((s) => s.setLang);
  const t = useT();
  return (
    <span className="chip tool lang" title={t.common.language}>
      <svg className="flag" viewBox="0 0 18 12" aria-hidden="true">
        {FLAGS[lang]}
      </svg>
      <span className="lang-code">{lang.toUpperCase()}</span>
      {/* Encima de todo y transparente: el clic abre la lista del navegador, con los nombres completos. */}
      <select
        className="lang-select"
        value={lang}
        onChange={(e) => setLang(e.target.value as typeof lang)}
        aria-label={t.common.language}
      >
        {LANGS.map((l) => (
          <option key={l.id} value={l.id}>
            {l.name}
          </option>
        ))}
      </select>
    </span>
  );
}
