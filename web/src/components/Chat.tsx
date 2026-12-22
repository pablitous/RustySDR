import { useEffect, useRef, useState } from 'react';
import { connection } from '../connection';
import { useApp } from '../store';
import { locale, useT } from '../i18n';
import { Icon } from './Icon';

const NAME = 'rustysdr.chatName';

/** Botón y panel del chat entre los que están conectados. */
export function Chat() {
  const t = useT();
  const chat = useApp((s) => s.chat);
  const [open, setOpen] = useState(false);
  /** Hasta qué hora se leyó. */
  const [read, setRead] = useState(() => Date.now());
  if (!chat) return null;
  const last = chat.at(-1)?.time ?? 0;
  const unread = open ? 0 : chat.filter((l) => l.time > read).length;
  const toggle = () => {
    setRead(Math.max(last, Date.now()));
    setOpen(!open);
  };
  return (
    <div className="chat">
      <button
        className={`chip tool ${open ? 'active' : ''}`}
        aria-expanded={open}
        aria-label={unread ? t.chat.unread(unread) : t.chat.title}
        title={t.chat.title}
        onClick={toggle}
      >
        <Icon name="chat" /><span className="tool-text"> {t.chat.button}</span>
        {unread > 0 && <span className="unread">{unread > 9 ? '9+' : unread}</span>}
      </button>
      {open && <Panel close={toggle} />}
    </div>
  );
}

function Panel({ close }: { close: () => void }) {
  const t = useT();
  const chat = useApp((s) => s.chat) ?? [];
  const user = useApp((s) => s.user);
  const [name, setName] = useState(() => localStorage.getItem(NAME) ?? '');
  const [text, setText] = useState('');
  const list = useRef<HTMLUListElement>(null);
  const last = chat.at(-1);
  // Se baja solo, salvo que se esté leyendo más arriba.
  const atEnd = useRef(true);
  useEffect(() => {
    if (atEnd.current) list.current?.scrollTo(0, list.current.scrollHeight);
  }, [last]);

  return (
    <div
      className="popover chat-panel"
      role="dialog"
      aria-label={t.chat.title}
      onKeyDown={(e) => {
        if (e.key === 'Escape') close();
      }}
    >
      <ul
        ref={list}
        aria-live="polite"
        onScroll={(e) => {
          const u = e.currentTarget;
          atEnd.current = u.scrollHeight - u.scrollTop - u.clientHeight < 30;
        }}
      >
        {chat.length === 0 && <li className="hint">{t.chat.empty}</li>}
        {chat.map((l, i) => (
          <li key={`${l.time}-${i}`} className={l.notice ? 'notice' : ''}>
            <time>{new Date(l.time).toLocaleTimeString(locale(), { hour: '2-digit', minute: '2-digit' })}</time>{' '}
            <strong>
              {l.name}
              {l.verified && <span title={t.chat.verified}> ✓</span>}
            </strong>{' '}
            {l.text}
          </li>
        ))}
      </ul>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (!text.trim()) return;
          localStorage.setItem(NAME, name.trim());
          connection.send({ type: 'chat', name: name.trim(), text });
          setText('');
          atEnd.current = true;
        }}
      >
        {user ? (
          <small className="hint">{t.chat.as(user)}</small>
        ) : (
          <input
            value={name}
            maxLength={24}
            required
            placeholder={t.chat.name}
            aria-label={t.chat.name}
            onChange={(e) => setName(e.target.value)}
          />
        )}
        <div className="actions">
          <input
            autoFocus
            value={text}
            maxLength={400}
            placeholder={t.chat.message}
            aria-label={t.chat.message}
            onChange={(e) => setText(e.target.value)}
          />
          <button className="play" aria-label={t.chat.send}>
            <Icon name="right" />
          </button>
        </div>
      </form>
    </div>
  );
}
