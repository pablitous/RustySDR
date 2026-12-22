import { useState } from 'react';
import { connection } from '../connection';
import { formatMHz } from '../format';
import { setVisible, useApp } from '../store';
import { MODE_LABELS } from '../tuning';
import { Bookmarks } from './Bookmarks';
import { Chat } from './Chat';
import { ViewOptions } from './ViewOptions';
import { SMeter } from './SMeter';
import { LangSelect } from './LangSelect';
import { ThemePicker } from './ThemePicker';
import { t as tNow, useT } from '../i18n';
import { Icon } from './Icon';

export function TopBar() {
  const serverName = useApp((s) => s.serverName);
  const receivers = useApp((s) => s.receivers);
  const rx = useApp((s) => s.rx);
  const status = useApp((s) => s.status);
  const tunedOffset = useApp((s) => s.tunedOffset);
  const mode = useApp((s) => s.mode);
  const showStatus = useApp((s) => s.showStatus);
  const t = useT();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState('');
  /** Menú del celular, con todo lo que no entra en la barra. */
  const [menu, setMenu] = useState(false);

  const value = rx ? `${rx.receiver}|${rx.profile}` : '';
  const select = (v: string) => {
    setMenu(false);
    const [receiver, profile] = v.split('|');
    connection.send({ type: 'select_profile', receiver, profile: Number(profile) });
  };

  const statusText =
    status === 'open' ? rx?.device || t.top.connected : status === 'connecting' ? t.top.connecting : t.top.disconnected;
  const freq = rx ? rx.center_hz + tunedOffset : 0;
  const commit = () => {
    setEditing(false);
    if (!rx) return;
    const mhz = parseFloat(draft.replace(',', '.').replace(/\s/g, ''));
    if (!Number.isFinite(mhz)) return;
    const offset = mhz * 1e6 - rx.center_hz;
    if (Math.abs(offset) > rx.sample_rate / 2) {
      useApp.getState().set({ error: tNow().top.outOfBand(mhz) });
      return;
    }
    connection.tune(offset);
  };

  return (
    <header className="topbar">
      <div className="brand">
        <span className="logo" aria-hidden>
          ◢
        </span>
        <span>{serverName || 'RustySDR'}</span>
      </div>

      <div className="freq" title={t.top.freqTitle}>
        {editing ? (
          <input
            className="freq-input"
            autoFocus
            inputMode="decimal"
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onBlur={commit}
            onKeyDown={(e) => {
              if (e.key === 'Enter') commit();
              if (e.key === 'Escape') setEditing(false);
            }}
            aria-label={t.top.freqInput}
          />
        ) : (
          <button
            className="freq-value"
            onClick={() => {
              setDraft(rx ? (freq / 1e6).toFixed(4) : '');
              setEditing(true);
            }}
          >
            {rx ? formatMHz(freq) : '—'}
          </button>
        )}
        <small>MHz</small>
        <span className="mode">{MODE_LABELS[mode]}</span>
      </div>
      <Bookmarks />

      <SMeter />
      <Chat />

      <button
        className={`chip menu-button status-${status}`}
        aria-expanded={menu}
        aria-label={t.top.menu}
        onClick={() => setMenu(!menu)}
      >
        <Icon name="menu" size={20} />
      </button>
      {menu && <div className="menu-backdrop" onClick={() => setMenu(false)} />}
      <div className={`menu ${menu ? 'open' : ''}`}>

        <label className="profile">
          <span>{t.top.profile}</span>
          <select value={value} onChange={(e) => select(e.target.value)} disabled={status !== 'open'}>
            {receivers.flatMap((r) =>
              r.profiles.map((p, i) => (
                <option key={`${r.id}|${i}`} value={`${r.id}|${i}`}>
                  {r.name} · {p.name}
                </option>
              )),
            )}
          </select>
        </label>

        <span className={`status status-${status}`} title={statusText}>
          <span>{statusText}</span>
        </span>
        <button
          className={`chip ${showStatus ? 'active' : ''}`}
          aria-pressed={showStatus}
          onClick={() => setVisible({ showStatus: !showStatus })}
          title={t.status.title}
          aria-label={t.status.button}
        >
          <Icon name="status" /><span className="wide-text"> {t.status.button}</span>
        </button>
        <a className="chip settings-link" href="/map" target="rustysdr-map" title={t.top.mapTitle} aria-label={t.common.map}>
          <Icon name="map" /><span className="wide-text"> {t.common.map}</span>
        </a>
        <a className="chip settings-link" href="/settings" target="rustysdr-settings" title={t.top.settingsTitle} aria-label={t.common.settings}>
          <Icon name="settings" /><span className="wide-text"> {t.common.settings}</span>
        </a>
        <LangSelect />
        <ThemePicker />
        <ViewOptions />
      </div>
    </header>
  );
}
