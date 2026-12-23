import { useEffect, useState } from 'react';
import { recorder, useRecorder } from '../recorder';
import { scanner, useScan, type ScanSource } from '../scanner';
import { formatMHz } from '../format';
import { connection } from '../connection';
import { IQ_WIDTHS, iqMegabytes, useIqRecorder } from '../iqRecorder';
import { useApp } from '../store';
import { useT } from '../i18n';
import { Icon } from './Icon';

const clock = (s: number) =>
  `${s >= 3600 ? `${Math.floor(s / 3600)}:` : ''}${String(Math.floor(s / 60) % 60).padStart(2, '0')}:${String(s % 60).padStart(2, '0')}`;

/** Botones de grabar y de escanear. */
export function ScanRecord() {
  const t = useT();
  const audioOn = useApp((s) => s.audioOn);
  const format = useApp((s) => s.recordFormat);
  const { on, seconds } = useRecorder();
  const iqOn = useIqRecorder((s) => s.on);
  const canIq = useApp((s) => s.iqKhz > 0);

  // Sin audio no llega nada que grabar: se cierra el archivo.
  useEffect(() => {
    if (!audioOn && on) recorder.stop();
  }, [audioOn, on]);
  // Cerrar la página perdería lo grabado.
  useEffect(() => {
    if (!on && !iqOn) return;
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener('beforeunload', warn);
    return () => window.removeEventListener('beforeunload', warn);
  }, [on, iqOn]);

  return (
    <div className="group scan-record">
      <button
        className={`chip rec ${on ? 'on' : ''}`}
        disabled={!audioOn}
        aria-pressed={on}
        aria-label={t.record.label}
        title={!audioOn ? t.record.needsAudio : on ? t.record.stop : t.record.start(format.toUpperCase())}
        onClick={() => (on ? recorder.stop() : void recorder.start(format))}
      >
        <span className="rec-dot" aria-hidden /> {on ? clock(seconds) : 'REC'}
      </button>
      {canIq && <Iq />}
      <Scan />
    </div>
  );
}

/** Grabar un pedazo de la banda sin demodular. */
function Iq() {
  const t = useT();
  const [open, setOpen] = useState(false);
  const { on, seconds, freq, khz } = useIqRecorder();
  const most = useApp((s) => s.iqKhz);
  const band = useApp((s) => (s.rx?.sample_rate ?? 0) / 1000);
  const tuned = useApp((s) => (s.rx ? s.rx.center_hz + s.tunedOffset : 0));
  const widths = IQ_WIDTHS.filter((w) => w <= most && w <= band);
  const width = widths.includes(khz) ? khz : (widths.at(-1) ?? 0);
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false);
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open]);

  return (
    <div className="scan">
      <button
        className={`chip rec ${on ? 'on' : ''}`}
        aria-expanded={on ? undefined : open}
        aria-label={t.iq.title}
        title={on ? t.iq.stop(formatMHz(freq)) : t.iq.title}
        onClick={() => (on ? connection.stopIq() : setOpen(!open))}
      >
        {on ? (
          <>
            <span className="rec-dot" aria-hidden /> IQ {clock(seconds)}
          </>
        ) : (
          'IQ'
        )}
      </button>
      {open && !on && (
        <>
          <div className="popover-backdrop" onClick={() => setOpen(false)} />
          <div className="popover" role="dialog" aria-label={t.iq.title}>
            <label>
              {t.iq.width(formatMHz(tuned))}
              <select value={width} onChange={(e) => useIqRecorder.setState({ khz: Number(e.target.value) })}>
                {widths.map((w) => (
                  <option key={w} value={w}>
                    {t.iq.option(w, Math.round(iqMegabytes(w)))}
                  </option>
                ))}
              </select>
            </label>
            <div className="actions">
              <button
                className="play"
                disabled={!width}
                onClick={() => {
                  setOpen(false);
                  connection.recordIq(width);
                }}
              >
                <span>{t.iq.start}</span>
              </button>
            </div>
            <p className="hint">{t.iq.hint}</p>
          </div>
        </>
      )}
    </div>
  );
}

function Scan() {
  const t = useT();
  const t_ = t.scan;
  const [open, setOpen] = useState(false);
  const { on, source, threshold, count, holding } = useScan();
  const center = useApp((s) => s.rx?.center_hz ?? 0);
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false);
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open]);

  return (
    <div className="scan">
      <button
        className={`chip ${on ? 'active' : ''}`}
        aria-expanded={open}
        aria-label={t_.title}
        title={t_.title}
        onClick={() => setOpen(!open)}
      >
        <Icon name="scan" />
        <span className="scan-text"> SCAN</span>
      </button>
      {open && (
        <>
          <div className="popover-backdrop" onClick={() => setOpen(false)} />
          <div className="popover" role="dialog" aria-label={t_.title}>
            <label>
              {t_.what}
              <select
                value={source}
                onChange={(e) => {
                  const next = e.target.value as ScanSource;
                  if (on) scanner.start(next);
                  else useScan.setState({ source: next });
                }}
              >
                <option value="marks">{t_.marks}</option>
                <option value="mine">{t_.mine}</option>
                <option value="channels">{t_.channels}</option>
              </select>
            </label>
            <label>
              {t_.threshold(threshold)}
              <input
                type="range"
                min={6}
                max={40}
                value={threshold}
                onChange={(e) => scanner.setThreshold(Number(e.target.value))}
              />
            </label>
            {on && (
              <p className="hint" role="status">
                {count === 0
                  ? t_.none
                  : holding
                    ? t_.holding(`${formatMHz(center + holding.offset)} MHz${holding.name ? ` · ${holding.name}` : ''}`)
                    : t_.searching(count)}
              </p>
            )}
            <div className="actions">
              <button className="play" onClick={() => (on ? scanner.stop() : scanner.start(source))}>
                <span>{on ? t_.stop : t_.start}</span>
              </button>
              <button className="chip" disabled={!holding} onClick={() => scanner.skip()} title={t_.skipHint}>
                {t_.skip}
              </button>
            </div>
            <p className="hint">{t_.hint}</p>
          </div>
        </>
      )}
    </div>
  );
}
