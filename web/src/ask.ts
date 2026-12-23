// Preguntas de sí o no, y qué se perdería al irse de la página. Los carteles del navegador no sirven para todo: en la
// aplicación de escritorio para Mac no aparecen.
import { t } from './i18n';

/** Pregunta y espera la respuesta. */
export function ask(text: string): Promise<boolean> {
  const box = document.createElement('dialog');
  box.className = 'link-prompt';
  const p = document.createElement('p');
  p.textContent = text;
  const actions = document.createElement('div');
  actions.className = 'actions';
  const button = (label: string, className: string, value: string) => {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = className;
    b.textContent = label;
    b.onclick = () => box.close(value);
    return b;
  };
  actions.append(button(t().common.accept, 'play', 'yes'), button(t().common.cancel, 'chip', ''));
  box.append(p, actions);
  // Lo de abajo no se tiene que enterar: se cerraría con Escape, o tomaría un atajo.
  box.addEventListener('keydown', (e) => e.stopPropagation());
  document.body.append(box);
  box.showModal();
  return new Promise((done) => {
    box.addEventListener('close', () => {
      box.remove();
      done(box.returnValue === 'yes');
    });
  });
}

type Reason = { text: () => string; warn: (e: BeforeUnloadEvent) => void };
const reasons = new Set<Reason>();

/** Avisa antes de irse de la página, hasta que se llame a lo que devuelve. */
export function holdPage(text: () => string): () => void {
  const reason = { text, warn: (e: BeforeUnloadEvent) => e.preventDefault() };
  reasons.add(reason);
  window.addEventListener('beforeunload', reason.warn);
  return () => {
    reasons.delete(reason);
    window.removeEventListener('beforeunload', reason.warn);
  };
}

/** Se va a otra dirección, si no se pierde nada o la persona está de acuerdo. */
export async function leaveTo(url: string): Promise<void> {
  if (document.querySelector('dialog[open]')) return;
  for (const r of [...reasons]) if (!(await ask(r.text()))) return;
  // Ya se preguntó.
  for (const r of reasons) window.removeEventListener('beforeunload', r.warn);
  location.assign(url);
}

declare global {
  interface Window {
    /** La llama la aplicación de escritorio al cerrar la ventana: ver `apps/desktop/src-tauri/src/windows.rs`. */
    closeWindow?: () => void;
  }
}
window.closeWindow = () => void leaveTo('/close-window');
