import { LANGS, useLang, useT } from '../i18n';

/** Selector del idioma de la interfaz (se recuerda en este navegador). */
export function LangSelect() {
  const lang = useLang((s) => s.lang);
  const setLang = useLang((s) => s.setLang);
  const t = useT();
  return (
    <select
      className="chip lang-select"
      value={lang}
      onChange={(e) => setLang(e.target.value as typeof lang)}
      aria-label={t.common.language}
      title={t.common.language}
    >
      {LANGS.map((l) => (
        <option key={l.id} value={l.id}>
          {l.name}
        </option>
      ))}
    </select>
  );
}
