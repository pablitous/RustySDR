import { create } from 'zustand';
import { es, type Dict } from './es';
import { en } from './en';

/** Idiomas de la interfaz. Para sumar uno: copiá `en.ts`, traducilo y agregalo acá. */
export type Lang = 'es' | 'en';

export const LANGS: { id: Lang; name: string }[] = [
  { id: 'es', name: 'Español' },
  { id: 'en', name: 'English' },
];

const DICTS: Record<Lang, Dict> = { es, en };
const KEY = 'rustysdr.lang';

const isLang = (v: unknown): v is Lang => LANGS.some((l) => l.id === v);

/** El del navegador, si es uno de los nuestros; si no, inglés. */
function browserLang(): Lang {
  for (const l of navigator.languages ?? [navigator.language]) {
    const base = l.toLowerCase().split('-')[0];
    if (isLang(base)) return base;
  }
  return 'en';
}

const saved = localStorage.getItem(KEY);

/** El elegido antes en este navegador o, si no, el del navegador (hasta saber el del servidor). */
function initial(): Lang {
  return isLang(saved) ? saved : browserLang();
}

interface LangStore {
  lang: Lang;
  setLang: (lang: Lang) => void;
}

export const useLang = create<LangStore>((set) => ({
  lang: initial(),
  setLang: (lang) => {
    localStorage.setItem(KEY, lang);
    set({ lang });
  },
}));

/** El idioma de un enlace: vale para esta visita, sin cambiar el que se haya elegido. */
let visiting = false;
export function visitLang(lang: Lang) {
  visiting = true;
  useLang.setState({ lang });
}

// Quien no eligió idioma usa el predeterminado que se configuró en el servidor (si hay uno).
if (!isLang(saved)) {
  fetch('/api/v2/status')
    .then((r) => (r.ok ? r.json() : null))
    .then((s: { language?: unknown } | null) => {
      if (isLang(s?.language) && !visiting && !isLang(localStorage.getItem(KEY))) useLang.setState({ lang: s.language });
    })
    .catch(() => {});
}

const apply = (lang: Lang) => {
  document.documentElement.lang = lang;
};
apply(useLang.getState().lang);
useLang.subscribe((s) => apply(s.lang));

// Si se cambia en otra pestaña (mapa, configuración), esta también cambia.
window.addEventListener('storage', (ev) => {
  if (ev.key === KEY && isLang(ev.newValue) && ev.newValue !== useLang.getState().lang) {
    useLang.setState({ lang: ev.newValue });
  }
});

/** Textos del idioma actual, para componentes de React (se vuelven a dibujar al cambiarlo). */
export const useT = (): Dict => DICTS[useLang((s) => s.lang)];

/** Textos del idioma actual, fuera de React. */
export const t = (): Dict => DICTS[useLang.getState().lang];

export const currentLang = (): Lang => useLang.getState().lang;

/** Locale para fechas y números con `toLocaleString`. */
export const locale = (): string => (currentLang() === 'es' ? 'es-AR' : 'en-US');

export type { Dict };
