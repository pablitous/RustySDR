import { useEffect, useRef } from 'react';
import { formatMHz } from '../format';
import { useT } from '../i18n';
import { imageUrl, liveImage } from '../liveImage';
import type { DigitalMode, ImageInfo } from '../protocol';
import { useApp } from '../store';
import { MODE_LABELS } from '../tuning';

const when = (ms: number) => new Date(ms).toISOString().slice(0, 16).replace('T', ' ');

/** SSTV y fax: la imagen que está llegando y, abajo, las recibidas. */
export function ImagePanel() {
  const mode = useApp((s) => s.mode) as DigitalMode;
  const live = useApp((s) => s.image);
  const images = useApp((s) => s.images);
  const dial = useApp((s) => (s.rx ? s.rx.center_hz + s.tunedOffset : 0));
  const t = useT();
  const box = useRef<HTMLDivElement>(null);

  // El lienzo es uno solo y vive fuera de React.
  const shown = live !== null;
  useEffect(() => {
    if (shown) box.current?.replaceChildren(liveImage.canvas);
  }, [shown]);

  useEffect(() => {
    let current = true;
    fetch('/api/v2/images')
      .then((r) => (r.ok ? (r.json() as Promise<ImageInfo[]>) : Promise.reject(r.status)))
      .then((list) => current && useApp.getState().set({ images: list }))
      .catch(() => {});
    return () => {
      current = false;
    };
  }, []);

  return (
    <aside className="decoded" aria-label={t.images.label}>
      <header className="decoded-head">
        <div>
          <strong>{MODE_LABELS[mode]}</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
        </div>
      </header>
      <div className="images">
        {live ? (
          <figure className="image-live">
            <div ref={box} />
            <figcaption>
              {live.format} ·{' '}
              {live.done ? (
                live.saved ? t.images.saved : t.images.tooShort
              ) : (
                <b>
                  {live.height
                    ? t.images.receiving(Math.round((100 * live.rows) / live.height))
                    : // En vivo llega un renglón de cada dos.
                      t.images.receivingRows(live.rows * 2)}
                </b>
              )}
            </figcaption>
          </figure>
        ) : (
          <p className="muted">{mode === 'fax' ? t.images.hintFax : mode === 'meteor' ? t.images.hintMeteor : t.images.hint}</p>
        )}
        {images.length > 0 && (
          <>
            <h3>{t.images.received(images.length)}</h3>
            <ul className="image-list">
              {images.map((i) => (
                <li key={i.file}>
                  <a href={imageUrl(i)} target="_blank" rel="noreferrer" title={t.images.open}>
                    <img src={imageUrl(i)} alt={`${i.format}, ${when(i.time)} UTC`} loading="lazy" />
                  </a>
                  <span>{when(i.time)}</span>
                  <span className="muted">
                    {formatMHz(i.freq)} · {i.format}
                  </span>
                </li>
              ))}
            </ul>
          </>
        )}
      </div>
    </aside>
  );
}
