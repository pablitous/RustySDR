import { useState } from 'react';
import { connection } from '../connection';
import { formatMHz } from '../format';
import { setVisible, useApp } from '../store';
import { MODE_LABELS } from '../tuning';
import { Bookmarks } from './Bookmarks';
import { Chat } from './Chat';
import { MoreLinks } from './MoreLinks';
import { ViewOptions } from './ViewOptions';
import { Logo } from './Logo';
import { ProfilePicker } from './ProfilePicker';
import { StationLabel } from './StationLabel';
import { Share } from './Share';
import { SMeter } from './SMeter';
import { LangSelect } from './LangSelect';
import { ThemePicker } from './ThemePicker';
import { t as tNow, useT } from '../i18n';
import { Icon } from './Icon';

export function TopBar() {
  const serverName = useApp((s) => s.serverName);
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
        <Logo />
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
      <Share />
      <StationLabel />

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

        <ProfilePicker onPick={() => setMenu(false)} />
        <Bookmarks onPick={() => setMenu(false)} />

        <span className={`status status-${status}`} title={statusText}>
          <span>{statusText}</span>
        </span>
        <button
          className={`chip tool ${showStatus ? 'active' : ''}`}
          aria-pressed={showStatus}
          onClick={() => setVisible({ showStatus: !showStatus })}
          title={t.status.title}
          aria-label={t.status.button}
        >
          <Icon name="status" /><span className="tool-text"> {t.status.button}</span>
        </button>
        <a className="chip tool settings-link" href="/map" target="rustysdr-map" title={t.top.mapTitle} aria-label={t.common.map}>
          <Icon name="map" /><span className="tool-text"> {t.common.map}</span>
        </a>
        <MoreLinks />
        <a className="chip tool settings-link" href="/settings" target="rustysdr-settings" title={t.top.settingsTitle} aria-label={t.common.settings}>
          <Icon name="settings" /><span className="tool-text"> {t.common.settings}</span>
        </a>
        <LangSelect />
        <ThemePicker />
        <ViewOptions />
        <StationLabel />
      </div>
    </header>
  );
}
