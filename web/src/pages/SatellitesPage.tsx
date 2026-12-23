// Próximos pases de satélites sobre el receptor, y las imágenes que mandaron.
import { useEffect, useMemo, useState } from 'react';
import { ListenLock } from '../components/ListenLock';
import { clock, formatMHz } from '../format';
import { locale, useT } from '../i18n';
import { imageUrl } from '../liveImage';
import type { ImageInfo } from '../protocol';
import { problemText, useSky, type Pass, type SatelliteNow } from '../satellites';
import { parseHz } from '../settings/api';
import { MODE_LABELS } from '../tuning';
import { PageHead } from './PageHead';
import { SkyView } from './SkyView';

const IMAGES = 24;
const same = (a: Pass, b: Pass) => a.norad === b.norad && Math.abs(a.peak - b.peak) < 120_000;

export function SatellitesPage() {
  const t = useT();
  const s_ = t.satellites;
  const { sky, status, reload } = useSky();
  const [picked, setPicked] = useState<Pass | null>(null);
  const [only, setOnly] = useState(0);
  const [images, setImages] = useState<ImageInfo[]>([]);
  const [, tick] = useState(0);
  // Lo que falta se cuenta con el reloj del servidor.
  const [skew, setSkew] = useState(0);
  useEffect(() => {
    if (sky) setSkew(sky.now - Date.now());
  }, [sky]);
  useEffect(() => {
    const id = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(id);
  }, []);
  useEffect(() => {
    document.title = `${s_.title} · RustySDR`;
  }, [s_]);
  const receiving = sky?.satellites.some((s) => s.receiving) ?? false;
  useEffect(() => {
    if (status === 401) return;
    fetch('/api/v2/images')
      .then((r) => (r.ok ? (r.json() as Promise<ImageInfo[]>) : []))
      .then(setImages)
      .catch(() => {});
  }, [receiving, status]);

  const now = Date.now() + skew;
  const list = (sky?.passes ?? []).filter((p) => p.end > now && (!only || p.norad === only));
  const next = list[0];
  const shown = (picked && list.find((p) => same(p, picked))) || next;
  const days = useMemo(() => {
    const groups: { day: string; list: Pass[] }[] = [];
    for (const p of list) {
      const day = new Date(p.start).toLocaleDateString(locale(), { weekday: 'long', day: 'numeric', month: 'long' });
      if (groups.at(-1)?.day !== day) groups.push({ day, list: [] });
      groups.at(-1)!.list.push(p);
    }
    return groups;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sky, only, list.length]);
  const freqs = sky?.satellites.flatMap((s) => s.downlinks.map((d) => parseHz(d.freq) ?? 0)) ?? [];
  const received = images.filter((i) => freqs.some((f) => Math.abs(f - i.freq) < 5000)).slice(0, IMAGES);
  const satellite = (norad: number) => sky?.satellites.find((s) => s.norad === norad);
  const where = (s: SatelliteNow) => {
    if (s.receiving) return s_.receiving;
    if (s.elevation === null || s.azimuth === null) return s_.noOrbit;
    return s.elevation > 0 ? s_.visible(Math.round(s.elevation), s_.toward(s.azimuth)) : s_.below;
  };

  if (status === 401) return <ListenLock onDone={reload} />;
  return (
    <div className="page">
      <PageHead title={s_.title} />
      <main className="page-body">
        <div className="page-inner">
          {sky && !sky.located && (
            <p className="page-empty">
              {s_.noLocation} <a href="/settings#general">{t.common.settings}</a>
            </p>
          )}
          {sky?.problem && <div className="banner">{problemText(sky)}</div>}
          {sky?.located && !next && <p className="page-empty">{sky.satellites.some((s) => s.place) ? s_.none : s_.loading}</p>}
          {shown && (
            <section className="card next-pass">
              <div className="about">
                <h2>{shown.name}</h2>
                <p className="countdown">{shown.start > now ? s_.startsIn(shown.start - now) : s_.passing(shown.end - now)}</p>
                <p>
                  {new Date(shown.start).toLocaleDateString(locale(), { weekday: 'long', day: 'numeric', month: 'long' })},{' '}
                  {clock(shown.start)} – {clock(shown.end)}
                </p>
                <p>{s_.highest(Math.round(shown.max_elevation), clock(shown.peak))}</p>
                <p className="hint">
                  {satellite(shown.norad)
                    ?.downlinks.map((d) => `${formatMHz(parseHz(d.freq) ?? 0)} MHz ${MODE_LABELS[d.mode] ?? d.mode}`)
                    .join(' · ')}
                </p>
                <p className="hint">{sky?.receive && satellite(shown.norad)?.receive ? s_.willReceive : s_.willNotReceive}</p>
              </div>
              <SkyView pass={shown} now={shown.start <= now ? satellite(shown.norad) : undefined} />
            </section>
          )}
          {sky && sky.satellites.length > 0 && sky.located && (
            <section className="card">
              <div className="card-head">
                <h2>{s_.now}</h2>
                <a className="chip as-button" href="/map">
                  {t.common.viewOnMap}
                </a>
              </div>
              <ul className="task-list">
                {sky.satellites.map((s) => (
                  <li key={s.norad}>
                    <strong>{s.name}</strong>
                    {s.range_km !== null && s.place && (
                      <small>{s_.far(Math.round(s.range_km).toLocaleString(locale()), Math.round(s.place.alt_km).toLocaleString(locale()))}</small>
                    )}
                    {s.old && <small>{s_.old}</small>}
                    <span className={`state ${s.receiving ? 'recording' : (s.elevation ?? -1) > 0 ? 'listening' : ''}`}>{where(s)}</span>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {sky && sky.passes.length > 0 && (
            <section className="card">
              <div className="card-head">
                <h2>{s_.next}</h2>
                {sky.satellites.length > 1 && (
                  <label className="field">
                    <select value={only} aria-label={s_.filter} onChange={(e) => setOnly(Number(e.target.value))}>
                      <option value={0}>{t.common.all}</option>
                      {sky.satellites.map((s) => (
                        <option key={s.norad} value={s.norad}>
                          {s.name}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
              </div>
              <p className="hint">{s_.nextHint(sky.min_elevation)}</p>
              {days.map((g) => (
                <div key={g.day}>
                  <h3 className="rec-day">{g.day}</h3>
                  <ul className="pass-list">
                    {g.list.map((p) => (
                      <li key={`${p.norad}-${p.peak}`}>
                        <button
                          aria-pressed={shown === p}
                          onClick={() => {
                            setPicked(p);
                            document.querySelector('.next-pass')?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
                          }}
                        >
                          <span className="time">
                            {clock(p.start)} – {clock(p.end)}
                          </span>
                          <strong>{p.name}</strong>
                          <span className="height">
                            <i style={{ width: `${(p.max_elevation / 90) * 100}%` }} />
                          </span>
                          <span className="degrees">{Math.round(p.max_elevation)}°</span>
                          <small>{s_.fromTo(s_.toward(p.path[0][0]), s_.toward(p.path.at(-1)![0]))}</small>
                        </button>
                      </li>
                    ))}
                  </ul>
                </div>
              ))}
            </section>
          )}
          {received.length > 0 && (
            <section className="card">
              <h2>{s_.images}</h2>
              <div className="pass-images">
                {received.map((i) => (
                  <a key={i.file} href={imageUrl(i)} target="_blank" rel="noreferrer">
                    <img src={imageUrl(i)} alt={i.format} loading="lazy" />
                    <small>
                      {new Date(i.time).toLocaleDateString(locale(), { day: 'numeric', month: 'short' })} {clock(i.time)} · {i.format}
                    </small>
                  </a>
                ))}
              </div>
            </section>
          )}
        </div>
      </main>
    </div>
  );
}
