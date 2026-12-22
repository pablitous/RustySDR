import { Fragment, useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { connection } from '../connection';
import { locale, useT } from '../i18n';
import type { ModeName, ProfileInfo, ReceiverInfo } from '../protocol';
import { useApp } from '../store';
import { MODE_LABELS } from '../tuning';
import { Icon } from './Icon';

/** Sin mayúsculas ni acentos, para que «avion» encuentre «Aviones» y «policia», «Policía». */
const plain = (s: string) =>
  s
    .normalize('NFD')
    .replace(/\p{Diacritic}/gu, '')
    .toLowerCase();

/** Todas las palabras tienen que estar; una frecuencia con decimales vale también si cae en la banda. */
function matches(text: string, p: ProfileInfo, words: string[]): boolean {
  return words.every((w) => {
    if (text.includes(w)) return true;
    const mhz = /^\d+[.,]\d+$/.test(w) ? Number(w.replace(',', '.')) : NaN;
    return Math.abs(mhz * 1e6 - p.center_hz) <= p.sample_rate / 2;
  });
}

const modeLabel = (mode: string) => MODE_LABELS[mode as ModeName] ?? mode;

/** Elige el perfil, con un buscador que filtra mientras se escribe. */
export function ProfilePicker({ onPick }: { onPick: () => void }) {
  const t = useT();
  const receivers = useApp((s) => s.receivers);
  const rx = useApp((s) => s.rx);
  const connected = useApp((s) => s.status === 'open');
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const receiver = receivers.find((r) => r.id === rx?.receiver);
  const current = rx && receiver?.profiles[rx.profile];
  const name = current ? `${receiver.name} · ${current.name}` : '—';

  const close = () => {
    setOpen(false);
    button.current?.focus();
  };
  return (
    <div className="profile">
      <span aria-hidden>{t.top.profile}</span>
      <button
        ref={button}
        className={`chip profile-button ${open ? 'active' : ''}`}
        disabled={!connected}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-label={`${t.top.profile}: ${name}`}
        title={name}
        onClick={() => setOpen(!open)}
      >
        <span>{name}</span>
        <Icon name="expand" size={14} />
      </button>
      {open && connected && (
        <>
          <div className="popover-backdrop" onClick={close} />
          <Search
            receivers={receivers}
            close={close}
            pick={(receiver, profile) => {
              close();
              onPick();
              connection.send({ type: 'select_profile', receiver, profile });
            }}
          />
        </>
      )}
    </div>
  );
}

function Search({
  receivers,
  close,
  pick,
}: {
  receivers: ReceiverInfo[];
  close: () => void;
  pick: (receiver: string, profile: number) => void;
}) {
  const t = useT();
  const rx = useApp((s) => s.rx);
  const [search, setSearch] = useState('');
  const all = useMemo(
    () =>
      receivers.flatMap((r) =>
        r.profiles.map((p, index) => ({
          r,
          p,
          index,
          text: plain(`${r.name} ${p.name} ${p.center_hz / 1e6} mhz ${modeLabel(p.mode)}`),
        })),
      ),
    [receivers],
  );
  const words = plain(search).split(/\s+/).filter(Boolean);
  const found = all.filter((o) => matches(o.text, o.p, words));
  const isCurrent = (o: (typeof all)[number]) => o.r.id === rx?.receiver && o.index === rx.profile;
  /** El marcado con las flechas: al abrir, el que está en uso; al buscar, el primero. */
  const [marked, setMarked] = useState(() => Math.max(0, all.findIndex(isCurrent)));
  const list = useRef<HTMLUListElement>(null);
  const first = useRef(true);
  useEffect(() => {
    list.current
      ?.querySelector('[data-marked]')
      ?.scrollIntoView({ block: first.current ? 'center' : 'nearest' });
    first.current = false;
  }, [marked, search]);

  const onKeyDown = (e: KeyboardEvent) => {
    const step = { ArrowDown: 1, ArrowUp: -1, PageDown: 8, PageUp: -8 }[e.key];
    if (step) setMarked(Math.max(0, Math.min(found.length - 1, marked + step)));
    else if (e.key === 'Enter' && found[marked]) pick(found[marked].r.id, found[marked].index);
    else if (e.key === 'Escape') close();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };

  return (
    <div className="popover profile-search" onKeyDown={onKeyDown}>
      <input
        type="search"
        role="combobox"
        // En el celular el teclado taparía la lista: aparece recién al tocar el buscador.
        autoFocus={matchMedia('(pointer: fine)').matches}
        value={search}
        placeholder={t.top.profileSearch}
        aria-label={t.top.profileSearch}
        aria-expanded
        aria-controls="profile-list"
        aria-activedescendant={found[marked] && `profile-${marked}`}
        onChange={(e) => {
          setSearch(e.target.value);
          setMarked(0);
        }}
      />
      {found.length === 0 && (
        <p className="hint" role="status">
          {t.top.profileNone}
        </p>
      )}
      <ul ref={list} id="profile-list" role="listbox" aria-label={t.top.profile}>
        {found.map((o, i) => (
          <Fragment key={`${o.r.id}|${o.index}`}>
            {receivers.length > 1 && o.r !== found[i - 1]?.r && (
              <li className="hint" role="presentation">
                {o.r.name}
              </li>
            )}
            <li
              id={`profile-${i}`}
              role="option"
              aria-selected={isCurrent(o)}
              data-marked={i === marked || undefined}
              title={o.p.name}
              onClick={() => pick(o.r.id, o.index)}
            >
              <span>{o.p.name}</span>
              <small>
                {(o.p.center_hz / 1e6).toLocaleString(locale(), { maximumFractionDigits: 3, useGrouping: false })} MHz · {modeLabel(o.p.mode)}
              </small>
            </li>
          </Fragment>
        ))}
      </ul>
    </div>
  );
}
