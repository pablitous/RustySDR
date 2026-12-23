import { ask } from '../ask';
import { useEffect, useState, type FormEvent } from 'react';
import { deleteBookmark, goTo, loadBookmarks, saveBookmark } from '../bookmarks';
import { formatMHz } from '../format';
import { useT } from '../i18n';
import type { Bookmark } from '../protocol';
import { useApp } from '../store';
import { MODE_LABELS } from '../tuning';
import { Icon } from './Icon';

/** Con más que estos, aparece el buscador. */
const SEARCH_FROM = 8;

/** Botón con los bookmarks propios: guardar lo que se escucha, ir a uno, cambiarlo o borrarlo. */
export function Bookmarks({ onPick }: { onPick: () => void }) {
  const t = useT();
  const [open, setOpen] = useState(false);

  // La sesión se inicia en otra pestaña: al volver ya se ven los propios.
  useEffect(() => {
    const onFocus = () => void loadBookmarks();
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, []);
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open]);

  return (
    <div className="bookmarks">
      <button
        className={`chip tool star ${open ? 'active' : ''}`}
        aria-expanded={open}
        aria-label={t.bookmarks.title}
        title={t.bookmarks.title}
        onClick={() => setOpen(!open)}
      >
        <Icon name="bookmark" /><span className="tool-text"> {t.ruler.marks}</span>
      </button>
      {open && (
        <>
          <div className="popover-backdrop" onClick={() => setOpen(false)} />
          <div className="popover" role="dialog" aria-label={t.bookmarks.title}>
            <Panel
              close={() => {
                setOpen(false);
                onPick();
              }}
            />
          </div>
        </>
      )}
    </div>
  );
}

function Panel({ close }: { close: () => void }) {
  const t = useT();
  const user = useApp((s) => s.user);
  const all = useApp((s) => s.bookmarks);
  /** El que se está cambiando; `new` = guardar lo que se escucha. */
  const [edit, setEdit] = useState<Bookmark | 'new' | null>(null);
  const [search, setSearch] = useState('');
  const words = search.trim().toLowerCase();
  const marks = all.filter((b) => `${b.name} ${b.description ?? ''} ${b.freq_hz / 1e6}`.toLowerCase().includes(words));

  if (edit) return <Form mark={edit === 'new' ? null : edit} done={() => setEdit(null)} />;
  return (
    <>
      {user ? (
        <button className="play" onClick={() => setEdit('new')}>
          <span>+ {t.bookmarks.add}</span>
        </button>
      ) : (
        <p className="hint">
          {t.bookmarks.signIn}{' '}
          <a href="/settings" target="rustysdr-settings">
            {t.bookmarks.signInLink}
          </a>
        </p>
      )}
      {all.length > SEARCH_FROM && (
        <input
          type="search"
          value={search}
          placeholder={t.bookmarks.search}
          aria-label={t.bookmarks.search}
          onChange={(e) => setSearch(e.target.value)}
        />
      )}
      {user && all.length === 0 && <p className="hint">{t.bookmarks.empty}</p>}
      <ul>
        {marks.map((b) => (
          <li key={b.id}>
            <button
              className="go"
              title={b.description}
              onClick={() => {
                goTo(b);
                close();
              }}
            >
              <strong>{b.name}</strong>
              <small>
                {formatMHz(b.freq_hz)} MHz · {MODE_LABELS[b.mode]}
                {b.public && b.mine && ` · ${t.bookmarks.isPublic}`}
              </small>
            </button>
            {b.mine && (
              <button
                className="chip"
                title={t.bookmarks.edit}
                aria-label={`${t.bookmarks.edit}: ${b.name}`}
                onClick={() => setEdit(b)}
              >
                <Icon name="edit" size={14} />
              </button>
            )}
          </li>
        ))}
      </ul>
    </>
  );
}

function Form({ mark, done }: { mark: Bookmark | null; done: () => void }) {
  const t = useT();
  const modes = useApp((s) => s.modes);
  // Al abrirlo se copia lo que se escucha en ese momento.
  const [draft, setDraft] = useState(() => {
    const { rx, tunedOffset, mode } = useApp.getState();
    const freq = mark?.freq_hz ?? (rx ? rx.center_hz + tunedOffset : 0);
    return {
      name: mark?.name ?? '',
      mhz: String(+(freq / 1e6).toFixed(6)),
      mode: mark?.mode ?? mode,
      description: mark?.description ?? '',
      public: mark?.public ?? false,
    };
  });
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const change = (patch: Partial<typeof draft>) => setDraft({ ...draft, ...patch });

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    try {
      await action();
      done();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const { mhz, ...rest } = draft;
    const freq_hz = Math.round(Number(mhz.replace(',', '.')) * 1e6);
    if (!(freq_hz > 0)) setError(t.bookmarks.badFreq);
    else void run(() => saveBookmark({ id: mark?.id ?? 0, freq_hz, ...rest }));
  };

  return (
    <form onSubmit={submit}>
      <label>
        {t.bookmarks.name}
        <input autoFocus required maxLength={60} value={draft.name} onChange={(e) => change({ name: e.target.value })} />
      </label>
      <div className="pair">
        <label>
          {t.bookmarks.freq}
          <input inputMode="decimal" required value={draft.mhz} onChange={(e) => change({ mhz: e.target.value })} />
        </label>
        <label>
          {t.controls.mode}
          <select value={draft.mode} onChange={(e) => change({ mode: e.target.value as Bookmark['mode'] })}>
            {modes.map((m) => (
              <option key={m.name} value={m.name}>
                {MODE_LABELS[m.name]}
              </option>
            ))}
          </select>
        </label>
      </div>
      <label>
        {t.bookmarks.note}
        <input maxLength={300} value={draft.description} onChange={(e) => change({ description: e.target.value })} />
      </label>
      <label className="check">
        <input type="checkbox" checked={draft.public} onChange={(e) => change({ public: e.target.checked })} />
        {t.bookmarks.makePublic}
      </label>
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
      <div className="actions">
        <button className="play" disabled={busy}>
          <span>{t.bookmarks.save}</span>
        </button>
        <button type="button" className="chip" onClick={done}>
          {t.bookmarks.cancel}
        </button>
        {mark && (
          <button
            type="button"
            className="chip delete"
            disabled={busy}
            onClick={async () => {
              if (await ask(t.bookmarks.confirmDelete(mark.name))) void run(() => deleteBookmark(mark.id));
            }}
          >
            {t.bookmarks.delete}
          </button>
        )}
      </div>
    </form>
  );
}
