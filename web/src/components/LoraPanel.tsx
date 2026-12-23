import { useMemo, useState } from 'react';
import { useApp } from '../store';
import type { Decoded, LoraInfo } from '../protocol';
import { type Dict, useT } from '../i18n';
import { formatMHz } from '../format';
import { LORA_NETS, loraDetail, loraName } from '../loraText';
import { num } from '../sondeText';
import { Icon } from './Icon';

const utc = (ms: number) => new Date(ms).toISOString().slice(11, 19);

type Filter = 'all' | 'text' | LoraInfo['net'];
const FILTERS: Filter[] = ['all', 'text', 'aprs', 'meshtastic', 'meshcore', 'meshcom', 'lorawan', 'fanet'];

/** Redes de LoRa: lo que se recibió, lo más nuevo arriba. */
export function LoraPanel() {
  const t = useT();
  const decoded = useApp((s) => s.decoded);
  const rx = useApp((s) => s.rx);
  const tunedOffset = useApp((s) => s.tunedOffset);
  const set = useApp((s) => s.set);
  const problem = useApp((s) => (s.decoder.mode === s.mode ? s.decoder.problem : null));
  const [filter, setFilter] = useState<Filter>('all');
  const dial = rx ? rx.center_hz + tunedOffset : 0;

  const all = useMemo(() => decoded.filter((d) => d.lora), [decoded]);
  const rows = useMemo(
    () =>
      all.filter((d) => filter === 'all' || (filter === 'text' ? d.lora!.kind === 'text' : d.lora!.net === filter)).reverse(),
    [all, filter],
  );
  const stations = new Set(all.map((d) => `${d.lora!.net} ${d.callsign}`)).size;

  return (
    <aside className="decoded" aria-label={t.lora.label}>
      <header className="decoded-head">
        <div>
          <strong>LoRa</strong>
          <span className="muted"> · {formatMHz(dial)} MHz</span>
          <div className="muted small">{t.aprs.counts(all.length, stations)}</div>
        </div>
        <div className="decoded-actions">
          <select
            className="chip"
            value={filter}
            onChange={(e) => setFilter(e.target.value as Filter)}
            aria-label={t.lora.filter}
          >
            {FILTERS.map((k) => (
              <option key={k} value={k}>
                {k === 'all' ? t.lora.all : k === 'text' ? t.lora.onlyText : LORA_NETS[k]}
              </option>
            ))}
          </select>
          <button
            className="chip"
            onClick={() => set({ decoded: decoded.filter((d) => !d.lora) })}
            disabled={!all.length}
          >
            {t.common.clear}
          </button>
          <a className="chip" href="/map" target="rustysdr-map" title={t.lora.mapTitle}>
            <Icon name="map" size={14} /> {t.common.map}
          </a>
        </div>
      </header>
      {problem && (
        <div className="decoded-problem" role="alert">
          {problem}
        </div>
      )}
      <div className="decoded-list">
        {rows.length === 0 ? (
          !problem && <p className="muted empty">{all.length ? t.lora.nothing : t.lora.listening}</p>
        ) : (
          <ul className="aprs-list">
            {rows.map((d, i) => (
              <Frame key={`${d.time}-${rows.length - i}`} d={d} l={d.lora!} t={t} />
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}

function Frame({ d, l, t }: { d: Decoded; l: LoraInfo; t: Dict }) {
  const detail = loraDetail(l, t);
  const name = loraName(l, t);
  const to = l.to_name ?? l.to;
  return (
    <li className="aprs">
      <div className="aprs-line">
        <span className="num muted">{utc(d.time)}</span>
        <b className="lora-name" title={l.id}>
          {name}
        </b>
        <span className="badge">{LORA_NETS[l.net]}</span>
        {d.lat !== undefined && d.callsign && (
          <a
            className="loc right"
            href={`/map?call=${encodeURIComponent(d.callsign)}`}
            target="rustysdr-map"
            title={t.common.viewOnMap}
          >
            {t.aprs.mapLink}
          </a>
        )}
      </div>
      <div className="aprs-text">
        {to && (
          <>
            → <b title={l.to}>{to}</b>:{' '}
          </>
        )}
        {l.text ?? <span className="muted">{t.lora.kinds[l.kind] ?? l.kind}</span>}
      </div>
      {detail && <div className="aprs-detail">{detail}</div>}
      <div className="aprs-path">
        {[
          l.channel && l.channel !== 'private' && l.channel,
          l.hops ? t.lora.hops(l.hops) : false,
          l.via && t.aprs.via(l.via),
          `SF${l.sf} · ${num(l.bw / 1000, l.bw % 1000 ? 1 : 0)} kHz`,
          d.db != null && `${num(d.db)} dB`,
        ]
          .filter(Boolean)
          .join(' · ')}
      </div>
    </li>
  );
}
