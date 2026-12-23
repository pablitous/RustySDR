import { useEffect } from 'react';
import { connection } from './connection';
import { useApp } from './store';
import { TopBar } from './components/TopBar';
import { Waterfall } from './components/Waterfall';
import { Ruler } from './components/Ruler';
import { StatusPanel } from './components/StatusPanel';
import { AudioWaterfall } from './components/AudioWaterfall';
import { ControlPanel } from './components/ControlPanel';
import { tuneSteps } from './steps';
import { clock } from './format';
import { isDigital } from './tuning';
import { DecodedPanel } from './components/DecodedPanel';
import { loadPlugins } from './plugins';
import { watchActivity } from './activity';
import { listenForLinks } from './link';
import { listenForTuning } from './tuneLink';
import { scanner, useScan } from './scanner';
import { audioPlayer } from './audio';
import { reloadOnKey, resumeAudio, saveAudio } from './resume';
import { saveView } from './zoom';
import { useT } from './i18n';
import { Icon } from './components/Icon';
import { StationLabel } from './components/StationLabel';
import { Greeting } from './components/Greeting';
import { IdlePrompt } from './components/IdlePrompt';
import { ListenLock, SignInLink } from './components/ListenLock';
import { RewindBar } from './components/Rewind';
import { LinkPrompt } from './components/LinkPrompt';

export function App() {
  const error = useApp((s) => s.error);
  const notice = useApp((s) => s.rx?.notice);
  const version = useApp((s) => s.version);
  const set = useApp((s) => s.set);
  const announcement = useApp((s) => s.announcement);
  const goodbye = useApp((s) => s.goodbye);
  const opens = useApp((s) => s.opens);
  const locked = useApp((s) => s.locked);
  const digital = useApp((s) => isDigital(s.mode));
  const t = useT();

  useEffect(() => {
    connection.connect();
    const leave = () => {
      saveView();
      saveAudio();
      connection.leave();
    };
    window.addEventListener('pagehide', leave);
    return () => window.removeEventListener('pagehide', leave);
  }, []);
  useEffect(() => {
    void resumeAudio();
    window.addEventListener('keydown', reloadOnKey);
    return () => window.removeEventListener('keydown', reloadOnKey);
  }, []);
  useEffect(() => watchActivity(), []);
  useEffect(() => listenForTuning(), []);
  useEffect(() => listenForLinks(), []);
  useEffect(() => void loadPlugins(), []);

  // Flechas izquierda/derecha: sintonía por pasos (Shift = ×10).
  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      if (ev.target instanceof HTMLInputElement || ev.target instanceof HTMLSelectElement) return;
      const s = useApp.getState();
      if (ev.key === 'Escape' && useScan.getState().on) return scanner.stop();
      if (ev.key === 'm' || ev.key === 'M') {
        s.set({ muted: !s.muted });
        audioPlayer.setVolume(s.muted ? s.volume : 0);
        return;
      }
      if (ev.key !== 'ArrowLeft' && ev.key !== 'ArrowRight') return;
      if (!s.rx) return;
      ev.preventDefault();
      tuneSteps((ev.key === 'ArrowRight' ? 1 : -1) * (ev.shiftKey ? 10 : 1));
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  return (
    <div className="app">
      <TopBar />
      {notice && <div className="banner info">{notice}</div>}
      {announcement && (
        <div className="banner info" role="status">
          {announcement}
          <button className="banner-close" onClick={() => set({ announcement: null })} aria-label={t.common.close}>
            <Icon name="close" size={14} />
          </button>
        </div>
      )}
      {goodbye && (
        <div className="goodbye" role="alertdialog" aria-label={goodbye}>
          <p>
            {goodbye}
            {opens !== null && (
              <>
                <br />
                {t.access.opens(clock(opens))}
              </>
            )}
          </p>
          <button className="play" autoFocus onClick={() => connection.comeBack()}>
            <span>{t.app.comeBack}</span>
          </button>
          {opens !== null && <SignInLink />}
        </div>
      )}
      {locked && <ListenLock onDone={() => connection.comeBack()} />}
      <LinkPrompt />
      <Greeting />
      <IdlePrompt />
      {error && (
        <div className="banner" role="alert">
          {error}
          <button className="banner-close" onClick={() => set({ error: null })} aria-label={t.common.close}>
            <Icon name="close" size={14} />
          </button>
        </div>
      )}
      <div className={`workspace ${digital ? 'with-decoded' : ''}`}>
        <main className="main">
          <Ruler />
          <Waterfall />
          <div className="overlays">
            <StatusPanel />
            <AudioWaterfall />
          </div>
        </main>
        <DecodedPanel />
      </div>
      <RewindBar />
      <ControlPanel />
      <footer className="footer">
        <span>RustySDR {version}</span>
        <StationLabel />
        <span>{t.app.hints}</span>
      </footer>
    </div>
  );
}
