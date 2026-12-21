import { useLayoutEffect, useRef } from 'react';
import { formatMHz } from '../format';
import { useT } from '../i18n';
import type { DigitalMode } from '../protocol';
import { useApp } from '../store';
import { MODE_LABELS } from '../tuning';

/** Texto corrido de un modo como RTTY. Sigue al final, salvo que se haya subido a leer. */
export function TextPanel() {
  const mode = useApp((s) => s.mode) as DigitalMode;
  const text = useApp((s) => s.texts[mode] ?? '');
  const dial = useApp((s) => (s.rx ? s.rx.center_hz + s.tunedOffset : 0));
  const t = useT();
  const box = useRef<HTMLPreElement>(null);
  const atEnd = useRef(true);
  useLayoutEffect(() => {
    const el = box.current!;
    if (atEnd.current) el.scrollTop = el.scrollHeight;
  }, [text]);

  return (
    <aside className="decoded" aria-label={t.decoded.label(MODE_LABELS[mode])}>
      <header className="decoded-head">
        <div>
          <strong>{MODE_LABELS[mode]}</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
        </div>
        <div className="decoded-actions">
          <button
            className="chip"
            onClick={() => {
              const s = useApp.getState();
              s.set({ texts: { ...s.texts, [mode]: '' } });
            }}
            disabled={!text}
          >
            {t.common.clear}
          </button>
        </div>
      </header>
      <pre
        ref={box}
        className="decoded-text"
        onScroll={(ev) => {
          const el = ev.currentTarget;
          atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 20;
        }}
      >
        {text || <span className="muted">{t.decoded.textHint}</span>}
      </pre>
    </aside>
  );
}
