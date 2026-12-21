import { useEffect } from 'react';
import { connection } from './connection';
import { currentStep, useApp } from './store';
import { TopBar } from './components/TopBar';
import { Waterfall } from './components/Waterfall';
import { Ruler } from './components/Ruler';
import { StatusPanel } from './components/StatusPanel';
import { ControlPanel } from './components/ControlPanel';
import { isDigital, snapOffset } from './tuning';
import { DecodedPanel } from './components/DecodedPanel';
import { audioPlayer } from './audio';
import { useT } from './i18n';

export function App() {
  const error = useApp((s) => s.error);
  const notice = useApp((s) => s.rx?.notice);
  const version = useApp((s) => s.version);
  const set = useApp((s) => s.set);
  const digital = useApp((s) => isDigital(s.mode));
  const t = useT();

  useEffect(() => connection.connect(), []);

  // Flechas izquierda/derecha: sintonía por pasos (Shift = ×10).
  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      if (ev.target instanceof HTMLInputElement || ev.target instanceof HTMLSelectElement) return;
      const s = useApp.getState();
      if (ev.key === 'm' || ev.key === 'M') {
        s.set({ muted: !s.muted });
        audioPlayer.setVolume(s.muted ? s.volume : 0);
        return;
      }
      if (ev.key !== 'ArrowLeft' && ev.key !== 'ArrowRight') return;
      if (!s.rx) return;
      ev.preventDefault();
      const step = currentStep(s) * (ev.shiftKey ? 10 : 1);
      const next = snapOffset(s.rx.center_hz, s.tunedOffset + (ev.key === 'ArrowRight' ? step : -step), step);
      if (Math.abs(next) <= s.rx.sample_rate / 2) connection.tune(next);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  return (
    <div className="app">
      <TopBar />
      {notice && <div className="banner info">{notice}</div>}
      {error && (
        <div className="banner" role="alert">
          {error}
          <button className="banner-close" onClick={() => set({ error: null })} aria-label={t.common.close}>
            ×
          </button>
        </div>
      )}
      <div className={`workspace ${digital ? 'with-decoded' : ''}`}>
        <main className="main">
          <Ruler />
          <Waterfall />
          <StatusPanel />
        </main>
        <DecodedPanel />
      </div>
      <ControlPanel />
      <footer className="footer">
        <span>RustySDR {version}</span>
        <span>{t.app.hints}</span>
      </footer>
    </div>
  );
}
