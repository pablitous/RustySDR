import { useEffect, useMemo, useState } from 'react';
import { useApp } from '../store';
import { DIGITAL, MODE_LABELS, isDigital } from '../tuning';
import { formatMHz } from '../format';
import type { Decoded, DigitalMode } from '../protocol';
import { AcarsPanel } from './AcarsPanel';
import { AprsPanel } from './AprsPanel';
import { AisPanel } from './AisPanel';
import { CallPanel } from './CallPanel';
import { ImagePanel } from './ImagePanel';
import { PagerPanel } from './PagerPanel';
import { PlanePanel } from './PlanePanel';
import { ReportPanel } from './ReportPanel';
import { SensorPanel } from './SensorPanel';
import { SkimmerPanel } from './SkimmerPanel';
import { LoraPanel } from './LoraPanel';
import { SondePanel } from './SondePanel';
import { TextPanel } from './TextPanel';
import { useT } from '../i18n';
import { Icon } from './Icon';

const utc = (ms: number) => new Date(ms).toISOString().slice(11, 19);

/** Segundos que faltan para que termine el ciclo en curso (y se decodifique). */
function useCountdown(mode: DigitalMode | null) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!mode) return;
    const id = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(id);
  }, [mode]);
  if (!mode) return null;
  const len = DIGITAL[mode].cycle;
  if (!len) return null;
  return { left: Math.ceil((len - (now % len)) / 1000), progress: (now % len) / len };
}

const PANELS = {
  wsjt: WsjtPanel,
  aprs: AprsPanel,
  ais: AisPanel,
  text: TextPanel,
  image: ImagePanel,
  call: CallPanel,
  pager: PagerPanel,
  plane: PlanePanel,
  acars: AcarsPanel,
  sensor: SensorPanel,
  sonde: SondePanel,
  lora: LoraPanel,
  report: ReportPanel,
  skimmer: SkimmerPanel,
};

/** Un llamado general. En JS8 va después de quien llama: `LU1ABC: CQ CQ CQ GF05`. */
const isCq = (d: Decoded) => /^(\S+: )?(@ALLCALL )?CQ( |$)/.test(d.msg);

/** Panel de mensajes del modo digital elegido, con una pestaña para abrirlo y cerrarlo. */
export function DecodedPanel() {
  const mode = useApp((s) => s.mode);
  const open = useApp((s) => s.panelOpen);
  const count = useApp((s) => s.decoded.filter((d) => d.mode === mode).length);
  const set = useApp((s) => s.set);
  const t = useT();
  if (!isDigital(mode)) return null;
  const Panel = PANELS[DIGITAL[mode].panel];
  const toggle = () => {
    localStorage.setItem('rustysdr.panel', open ? 'closed' : 'open');
    set({ panelOpen: !open });
  };
  return (
    <div className={`decoded-wrap ${open ? 'open' : 'closed'}`}>
      <button
        className="decoded-toggle"
        onClick={toggle}
        aria-expanded={open}
        title={open ? t.decoded.hide : t.decoded.show}
      >
        <Icon name={open ? 'next' : 'previous'} size={14} />
        {!open && (
          <span className="decoded-toggle-text">
            {MODE_LABELS[mode]}
            {!['text', 'image', 'call'].includes(DIGITAL[mode].panel) && ` · ${count}`}
          </span>
        )}
      </button>
      {open && <Panel key={mode} />}
    </div>
  );
}

/** Mensajes de FT8, WSPR, JS8 y demás modos por ciclos, del modo elegido, el más nuevo arriba. */
function WsjtPanel() {
  const mode = useApp((s) => s.mode);
  const decoded = useApp((s) => s.decoded);
  const decoder = useApp((s) => s.decoder);
  const rx = useApp((s) => s.rx);
  const tunedOffset = useApp((s) => s.tunedOffset);
  const set = useApp((s) => s.set);
  const t = useT();
  const [onlyCq, setOnlyCq] = useState(false);
  const digital = isDigital(mode) ? mode : null;
  const countdown = useCountdown(digital);
  const dial = rx ? rx.center_hz + tunedOffset : 0;

  const rows = useMemo(() => {
    const list = decoded.filter((d) => d.mode === digital && (!onlyCq || isCq(d)));
    return list.slice().reverse();
  }, [decoded, digital, onlyCq]);

  if (!digital) return null;
  const stations = new Set(rows.map((d) => d.callsign).filter(Boolean)).size;

  return (
    <aside className="decoded" aria-label={t.decoded.label(MODE_LABELS[digital])}>
      <header className="decoded-head">
        <div>
          <strong>{MODE_LABELS[digital]}</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
          <div className="muted small">{t.decoded.counts(rows.length, stations)}</div>
        </div>
        <div className="decoded-actions">
          <label className="check" title={t.decoded.onlyCqTitle}>
            <input type="checkbox" checked={onlyCq} onChange={(e) => setOnlyCq(e.target.checked)} /> {t.decoded.onlyCq}
          </label>
          <button
            className="chip"
            onClick={() => set({ decoded: decoded.filter((d) => d.mode !== digital) })}
            disabled={!rows.length}
          >
            {t.common.clear}
          </button>
          <a className="chip" href="/map" target="rustysdr-map" title={t.decoded.mapTitle}>
            <Icon name="map" size={14} /> {t.common.map}
          </a>
        </div>
      </header>

      {decoder.problem && decoder.mode === digital ? (
        <div className="decoded-problem" role="alert">
          {decoder.problem}
        </div>
      ) : (
        countdown && (
          <div className="cycle" title={t.decoded.cycleTitle}>
            <div className="cycle-bar" style={{ width: `${countdown.progress * 100}%` }} />
            <span>{t.decoded.next(countdown.left)}</span>
          </div>
        )
      )}

      <div className="decoded-list">
        {rows.length === 0 ? (
          <p className="muted empty">{decoder.problem ? '' : t.decoded.listening((DIGITAL[digital].cycle ?? 0) / 1000)}</p>
        ) : (
          <table>
            <thead>
              <tr>
                <th>UTC</th>
                <th title={t.decoded.snr}>dB</th>
                <th title={t.decoded.dt}>DT</th>
                <th title={t.decoded.audioHz}>Hz</th>
                <th>{t.decoded.message}</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((d, i) => (
                <Row
                  key={`${d.time}-${d.freq}-${d.msg}-${i}`}
                  d={d}
                  dial={dial}
                  newCycle={i > 0 && rows[i - 1].time !== d.time}
                />
              ))}
            </tbody>
          </table>
        )}
      </div>
    </aside>
  );
}

function Row({ d, dial, newCycle }: { d: Decoded; dial: number; newCycle: boolean }) {
  const cq = isCq(d);
  return (
    <tr className={`${cq ? 'cq' : ''} ${newCycle ? 'cycle-start' : ''}`}>
      <td className="num">{utc(d.time)}</td>
      <td className="num">{d.db}</td>
      <td className="num">{d.dt?.toFixed(1)}</td>
      <td className="num">{Math.round(d.freq - dial)}</td>
      <td className="msg">
        <Message d={d} />
      </td>
    </tr>
  );
}

/** El mensaje con el indicativo resaltado y el locator como enlace al mapa. */
function Message({ d }: { d: Decoded }) {
  const t = useT();
  // En JS8 un texto largo va en varios ciclos, y solo el primero dice de quién es.
  const known = d.mode === 'js8' && d.callsign && !d.msg.includes(d.callsign);
  return (
    <>
      {known && <span className="muted">{d.callsign}… </span>}
      {d.msg.split(' ').map((w, i) => {
        const clean = w.replace(/[<>]/g, '');
        if (d.callsign && clean.replace(/:$/, '') === d.callsign) return <b key={i}>{w} </b>;
        if (d.locator && w === d.locator)
          return (
            <a
              key={i}
              className="loc"
              href={`/map?locator=${encodeURIComponent(w)}`}
              target="rustysdr-map"
              title={t.common.viewOnMap}
            >
              {w}{' '}
            </a>
          );
        return <span key={i}>{w} </span>;
      })}
    </>
  );
}
