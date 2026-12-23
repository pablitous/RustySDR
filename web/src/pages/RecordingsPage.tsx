// Grabaciones hechas en el servidor: escuchar, bajar y borrar.
import { ask } from '../ask';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Icon } from '../components/Icon';
import { ListenLock } from '../components/ListenLock';
import { clock, formatShort } from '../format';
import { locale, useT } from '../i18n';
import { listRecordings, recordingUrl, removeRecordings, type Recording, type Recordings } from '../recordings';
import { ApiError } from '../settings/api';
import { MODE_LABELS } from '../tuning';
import { tuneElsewhere } from '../tuneLink';
import { PageHead } from './PageHead';

const PAGE = 200;

/** 3725 → «1:02:05». */
export function duration(seconds: number): string {
  const s = Math.max(1, Math.round(seconds));
  const two = (n: number) => String(n).padStart(2, '0');
  const h = Math.floor(s / 3600);
  const m = Math.floor(s / 60) % 60;
  return h ? `${h}:${two(m)}:${two(s % 60)}` : `${m}:${two(s % 60)}`;
}

function size(bytes: number): string {
  const f = (n: number, digits: number) => n.toLocaleString(locale(), { maximumFractionDigits: digits });
  if (bytes >= 1e9) return `${f(bytes / 1e9, 2)} GB`;
  return bytes >= 1e6 ? `${f(bytes / 1e6, 1)} MB` : `${f(Math.max(1, bytes / 1e3), 0)} kB`;
}

export function RecordingsPage() {
  const t = useT();
  const r_ = t.recordings;
  const [data, setData] = useState<Recordings | null>(null);
  const [problem, setProblem] = useState<{ status: number; text: string } | null>(null);
  const [locked, setLocked] = useState(false);
  const [search, setSearch] = useState('');
  const [shown, setShown] = useState(PAGE);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [playing, setPlaying] = useState<Recording | null>(null);
  const [failed, setFailed] = useState(false);
  const audio = useRef<HTMLAudioElement>(null);

  const load = useCallback(async () => {
    try {
      setData(await listRecordings());
      setProblem(null);
      setLocked(false);
    } catch (e) {
      const status = e instanceof ApiError ? e.status : 0;
      // Sin mensaje propio, el que contesta es el receptor privado, que pide su contraseña.
      setLocked(status === 401 && (e as Error).message === 'Error 401');
      setProblem({ status, text: (e as Error).message });
    }
  }, []);
  useEffect(() => {
    void load();
    const id = setInterval(() => document.hidden || void load(), 10_000);
    return () => clearInterval(id);
  }, [load, t]);
  useEffect(() => {
    document.title = `${r_.title} · RustySDR`;
  }, [r_]);

  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const found = useMemo(
    () =>
      (data?.recordings ?? []).filter((r) => {
        const text = `${r.name} ${r.freq / 1e6} ${formatShort(r.freq)} ${MODE_LABELS[r.mode] ?? r.mode}`.toLowerCase();
        return words.every((w) => text.includes(w.replace(',', '.')));
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [data, search],
  );
  const days = useMemo(() => {
    const groups: { day: string; list: Recording[] }[] = [];
    for (const r of found.slice(0, shown)) {
      const day = new Date(r.time).toLocaleDateString(locale(), { weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });
      if (groups.at(-1)?.day !== day) groups.push({ day, list: [] });
      groups.at(-1)!.list.push(r);
    }
    return groups;
  }, [found, shown]);

  const play = (r: Recording) => {
    if (playing?.file === r.file && audio.current) {
      if (audio.current.paused) void audio.current.play();
      else audio.current.pause();
      return;
    }
    setFailed(false);
    setPlaying(r);
  };
  const remove = async (files: string[]) => {
    if (!(await ask(r_.confirmRemove(files.length)))) return;
    try {
      if (playing && files.includes(playing.file)) setPlaying(null);
      await removeRecordings(files);
      setPicked(new Set());
      await load();
    } catch (e) {
      setProblem({ status: 0, text: (e as Error).message });
    }
  };
  const pick = (file: string, on: boolean) =>
    setPicked((old) => {
      const next = new Set(old);
      if (on) next.add(file);
      else next.delete(file);
      return next;
    });
  const chosen = found.filter((r) => picked.has(r.file)).map((r) => r.file);
  const when = (ms: number) =>
    new Date(ms).toLocaleString(locale(), { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });

  if (locked) return <ListenLock onDone={() => void load()} />;
  return (
    <div className="page">
      <PageHead title={r_.title} />
      <main className="page-body">
        <div className="page-inner">
          {problem &&
            (problem.status === 401 ? (
              <p className="page-empty">
                {problem.text} <a href="/settings">{t.access.signIn}</a>
              </p>
            ) : (
              <div className="banner">{problem.text}</div>
            ))}
          {data && data.tasks.length > 0 && (
            <section className="card">
              <h2>{r_.scheduled}</h2>
              <ul className="task-list">
                {data.tasks.map((k, i) => (
                  <li key={i}>
                    <strong>{k.name}</strong>
                    <small>
                      {formatShort(k.freq)} · {MODE_LABELS[k.mode] ?? k.mode}
                      {k.from !== null && k.to !== null && ` · ${when(k.from)} – ${clock(k.to)}`}
                    </small>
                    <span className={`state ${k.state}`}>{r_.states[k.state]}</span>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {data && data.recordings.length === 0 && (
            <p className="page-empty">
              {r_.none} {data.can_delete && <a href="/settings#recordings">{r_.schedule}</a>}
            </p>
          )}
          {data && data.recordings.length > 0 && (
            <section className="card">
              <div className="rec-tools">
                <input
                  type="search"
                  value={search}
                  placeholder={r_.search}
                  aria-label={r_.search}
                  onChange={(e) => {
                    setSearch(e.target.value);
                    setShown(PAGE);
                  }}
                />
                {chosen.length > 0 && (
                  <button className="chip danger" onClick={() => void remove(chosen)}>
                    {r_.removeSome(chosen.length)}
                  </button>
                )}
                {data.can_delete && (
                  <a className="chip as-button" href="/settings#recordings">
                    {r_.schedule}
                  </a>
                )}
                <span className="hint">
                  {r_.count(found.length)} · {size(data.used_bytes)}
                  {data.max_mb > 0 && ` ${r_.of(size(data.max_mb * 1e6))}`}
                </span>
              </div>
              {found.length === 0 && <p className="hint">{r_.notFound}</p>}
              {days.map((g) => (
                <div key={g.day}>
                  <h3 className="rec-day">{g.day}</h3>
                  <ul className="rec-list">
                    {g.list.map((r) => (
                      <li
                        key={r.file}
                        className={`${playing?.file === r.file ? 'current' : ''} ${data.can_delete ? 'can-delete' : ''}`}
                      >
                        {data.can_delete && (
                          <input
                            type="checkbox"
                            aria-label={r_.pick(r.name)}
                            checked={picked.has(r.file)}
                            onChange={(e) => pick(r.file, e.target.checked)}
                          />
                        )}
                        <button className="chip hear" onClick={() => play(r)} title={r_.play} aria-label={`${r_.play}: ${r.name}`}>
                          <Icon name="play" />
                        </button>
                        <span className="what">
                          <strong>{r.name}</strong>
                          <small>
                            <time dateTime={new Date(r.time).toISOString()} title={`${new Date(r.time).toISOString().slice(11, 19)} UTC`}>
                              {new Date(r.time).toLocaleTimeString(locale(), { hourCycle: 'h23' })}
                            </time>
                            {` · ${formatShort(r.freq)} · ${MODE_LABELS[r.mode] ?? r.mode}`}
                          </small>
                        </span>
                        <span className="long">
                          {duration(r.seconds)}
                          <small>{size(r.bytes)}</small>
                        </span>
                        <span className="actions">
                          <button
                            className="chip"
                            title={r_.tune}
                            aria-label={r_.tune}
                            onClick={() => tuneElsewhere(r.freq, r.mode, () => {})}
                          >
                            <Icon name="antenna" />
                          </button>
                          <a className="chip" href={recordingUrl(r)} download={r.file} title={r_.download} aria-label={r_.download}>
                            <Icon name="download" />
                          </a>
                          {data.can_delete && (
                            <button className="chip danger" title={r_.remove} aria-label={r_.remove} onClick={() => void remove([r.file])}>
                              <Icon name="trash" />
                            </button>
                          )}
                        </span>
                      </li>
                    ))}
                  </ul>
                </div>
              ))}
              {found.length > shown && (
                <button className="chip" onClick={() => setShown(shown + PAGE)}>
                  {r_.more}
                </button>
              )}
            </section>
          )}
        </div>
      </main>
      {playing && (
        <footer className="rec-player">
          <strong>{playing.name}</strong>
          <span className="hint">
            {when(playing.time)} · {formatShort(playing.freq)}
          </span>
          <audio ref={audio} controls autoPlay src={recordingUrl(playing)} onError={() => setFailed(true)} />
          {failed && <span className="err">{r_.cannotPlay}</span>}
        </footer>
      )}
    </div>
  );
}
