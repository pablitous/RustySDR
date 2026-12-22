import { connection } from '../connection';
import { useT } from '../i18n';
import { useLink } from '../link';
import { useApp } from '../store';
import { Icon } from './Icon';

/** Lo que hay que preguntar al entrar por un enlace: si cambia el perfil de otros, y el clic para que suene. */
export function LinkPrompt() {
  const t = useT();
  const { ask, listen } = useLink();
  const audioOn = useApp((s) => s.audioOn);
  const connected = useApp((s) => s.status === 'open');

  if (ask) {
    const text = t.link.change(ask.profile, ask.others);
    return (
      <div
        className="link-prompt"
        role="alertdialog"
        aria-label={text}
        onKeyDown={(e) => e.key === 'Escape' && ask.answer(false)}
      >
        <p>{text}</p>
        <div className="actions">
          <button className="play" autoFocus onClick={() => ask.answer(true)}>
            <span>{t.link.yes}</span>
          </button>
          <button className="chip" onClick={() => ask.answer(false)}>
            {t.link.no}
          </button>
        </div>
      </div>
    );
  }
  if (!listen || audioOn) return null;
  const text = listen === 'again' ? t.link.again : t.link.listen;
  const close = () => useLink.setState({ listen: null });
  return (
    <div className="link-prompt" role="dialog" aria-label={text} onKeyDown={(e) => e.key === 'Escape' && close()}>
      <p>{text}</p>
      <div className="actions">
        <button
          className="play"
          autoFocus
          disabled={!connected}
          onClick={() => {
            close();
            void connection.setAudio(true);
          }}
        >
          <Icon name="play" /> <span>{t.controls.listen}</span>
        </button>
        <button className="chip" onClick={close}>
          {t.link.silent}
        </button>
      </div>
    </div>
  );
}
