import { useState } from 'react';
import { useT } from '../i18n';
import { PALETTE_NAMES, paletteGradient } from '../palette';
import { THEMES, THEME_NAMES, setPalette, setTheme, useTheme } from '../theme';
import { Icon } from './Icon';

/** Botón y panel para elegir los colores de la página y de la cascada. */
export function ThemePicker() {
  const { theme, palette } = useTheme();
  const t = useT();
  const [open, setOpen] = useState(false);
  const close = () => setOpen(false);
  return (
    <div className="themes">
      <button
        className={`chip tool ${open ? 'active' : ''}`}
        aria-expanded={open}
        aria-label={t.theme.title}
        title={t.theme.title}
        onClick={() => setOpen(!open)}
      >
        <Icon name="colors" /><span className="tool-text"> {t.theme.title}</span>
      </button>
      {open && (
        <>
          <div className="popover-backdrop" onClick={close} />
          <div
            className="popover theme-panel"
            role="dialog"
            aria-label={t.theme.title}
            onKeyDown={(e) => {
              if (e.key === 'Escape') close();
            }}
          >
            <p className="hint">{t.theme.page}</p>
            <div className="theme-list">
              {THEME_NAMES.map((name) => {
                const c = THEMES[name];
                return (
                  <button
                    key={name}
                    className="theme-choice"
                    aria-pressed={theme === name}
                    onClick={() => setTheme(name)}
                    style={{ background: c.panel, color: c.text, borderColor: theme === name ? c.accent : c.line }}
                  >
                    <i style={{ background: c.accent }} />
                    {t.theme.names[name]}
                  </button>
                );
              })}
            </div>
            <p className="hint">{t.theme.waterfall}</p>
            <div className="theme-list">
              {[null, ...PALETTE_NAMES].map((name) => (
                <button
                  key={name ?? 'auto'}
                  className="palette-choice"
                  aria-pressed={palette === name}
                  onClick={() => setPalette(name)}
                >
                  <i style={{ background: paletteGradient(name ?? THEMES[theme].palette) }} />
                  {name ? t.theme.palettes[name] : t.theme.auto}
                </button>
              ))}
            </div>
          </div>
        </>
      )}
    </div>
  );
}
