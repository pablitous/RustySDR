import { holdPage, leaveTo } from '../ask';
import { useCallback, useEffect, useState } from 'react';
import { api, ApiError, type Config, type ConfigResponse, type Me } from './api';
import { GeneralSection } from './GeneralSection';
import { ReceiversSection } from './ReceiversSection';
import { UsersSection } from './UsersSection';
import { ReportsSection } from './ReportsSection';
import { SatellitesSection } from './SatellitesSection';
import { RecordingsSection } from './RecordingsSection';
import { VisitorsSection } from './VisitorsSection';
import { ApiSection } from './ApiSection';
import { BackupSection } from './BackupSection';
import { Login } from './Login';
import { LangSelect } from '../components/LangSelect';
import { t as getT, useT } from '../i18n';
import { Icon } from '../components/Icon';

type Tab = 'general' | 'receivers' | 'recordings' | 'satellites' | 'reports' | 'visitors' | 'api' | 'users' | 'backup';

const TABS: Tab[] = ['general', 'receivers', 'recordings', 'satellites', 'reports', 'visitors', 'api', 'users', 'backup'];
/** La pestaña va en la dirección (`/settings#visitors`): sigue ahí al recargar y con el botón de atrás. */
const tabHere = (): Tab => TABS.find((id) => location.hash === `#${id}`) ?? 'general';
/** Las que cambian `config.toml`: llevan la barra para guardar. */
const CONFIG_TABS: Tab[] = ['general', 'receivers', 'recordings', 'satellites', 'reports', 'visitors', 'api'];

/** Pantalla de configuración (`/settings`): pide iniciar sesión y edita config.toml. */
export function Settings() {
  const [me, setMe] = useState<Me | null>(null);
  const [error, setError] = useState<string | null>(null);
  const t = useT();

  const refresh = useCallback(() => {
    api
      .me()
      .then(setMe)
      .catch((e: Error) => setError(e.message));
  }, []);
  useEffect(refresh, [refresh]);

  useEffect(() => {
    document.title = `${t.common.settings} · RustySDR`;
  }, [t]);

  return (
    <div className="settings">
      <header className="settings-top">
        {window.opener ? (
          <button
            className="back as-link"
            onClick={() => {
              window.close();
              setTimeout(() => (location.href = '/'), 300);
            }}
          >
            <Icon name="left" size={14} /> {t.settings.back}
          </button>
        ) : (
          <a
            className="back"
            href="/"
            onClick={(e) => {
              // Con Ctrl o Mayúsculas abre otra pestaña: de acá no se va.
              if (e.ctrlKey || e.metaKey || e.shiftKey) return;
              e.preventDefault();
              void leaveTo('/');
            }}
          >
            <Icon name="left" size={14} /> {t.settings.goTo}
          </a>
        )}
        <h1>{t.common.settings}</h1>
        {me?.user && (
          <span className="who">
            {me.user}
            <button
              className="chip"
              onClick={() => {
                void api.logout().then(refresh);
              }}
            >
              {t.settings.logout}
            </button>
          </span>
        )}
        <LangSelect />
      </header>
      {error && <div className="banner">{error}</div>}
      {!me ? (
        <p className="settings-loading">{t.settings.loading}</p>
      ) : me.user ? (
        <Editor onSessionLost={refresh} />
      ) : (
        <Login me={me} onDone={refresh} />
      )}
    </div>
  );
}

function Editor({ onSessionLost }: { onSessionLost: () => void }) {
  const t = useT();
  const [tab, setTab] = useState<Tab>(tabHere);
  const [loaded, setLoaded] = useState<ConfigResponse | null>(null);
  const [draft, setDraft] = useState<Config | null>(null);
  const [saving, setSaving] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);

  const handle = useCallback(
    (e: unknown) => {
      if (e instanceof ApiError && e.status === 401) onSessionLost();
      else setResult({ ok: false, text: e instanceof Error ? e.message : String(e) });
    },
    [onSessionLost],
  );

  useEffect(() => {
    api
      .getConfig()
      .then((r) => {
        setLoaded(r);
        setDraft(structuredClone(r.config));
      })
      .catch(handle);
  }, [handle]);

  useEffect(() => {
    const onHash = () => setTab(tabHere());
    window.addEventListener('hashchange', onHash);
    return () => window.removeEventListener('hashchange', onHash);
  }, []);

  const dirty = !!loaded && !!draft && JSON.stringify(loaded.config) !== JSON.stringify(draft);

  // Aviso al salir con cambios sin guardar.
  useEffect(() => {
    if (!dirty) return;
    return holdPage(() => getT().common.leaveUnsaved);
  }, [dirty]);

  if (!loaded || !draft) return <p className="settings-loading">{t.settings.loadingConfig}</p>;

  const update = (fn: (c: Config) => void) => {
    setDraft((d) => {
      const next = structuredClone(d!);
      fn(next);
      return next;
    });
    setResult(null);
  };

  const save = async () => {
    setSaving(true);
    setResult(null);
    try {
      const r = await api.putConfig(draft);
      const fresh = await api.getConfig();
      setLoaded(fresh);
      setDraft(structuredClone(fresh.config));
      setResult({
        ok: true,
        text: r.restart_required ? t.settings.savedRestart : t.settings.saved,
      });
    } catch (e) {
      handle(e);
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="settings-body">
      <nav className="settings-tabs" role="tablist">
        {TABS.map((id) => (
          <button
            key={id}
            role="tab"
            aria-selected={tab === id}
            className={`tab ${tab === id ? 'active' : ''}`}
            onClick={() => (location.hash = id)}
          >
            {t.settings.tabs[id]}
          </button>
        ))}
      </nav>

      <div className="settings-content">
        {loaded.env_overrides.length > 0 && CONFIG_TABS.includes(tab) && (
          <div className="banner info">{t.settings.envOverrides(loaded.env_overrides.join(', '))}</div>
        )}
        {tab === 'general' && <GeneralSection config={draft} update={update} wsjt={loaded?.wsjt} />}
        {tab === 'receivers' && (
          <ReceiversSection
            config={draft}
            update={update}
            modes={loaded.modes}
            defaults={loaded.default_profiles}
            onError={handle}
          />
        )}
        {tab === 'recordings' && <RecordingsSection config={draft} update={update} />}
        {tab === 'satellites' && <SatellitesSection config={draft} update={update} />}
        {tab === 'reports' && (
          <ReportsSection config={draft} saved={loaded.config} update={update} onError={handle} />
        )}
        {tab === 'visitors' && <VisitorsSection config={draft} update={update} onError={handle} />}
        {tab === 'api' && <ApiSection config={draft} saved={loaded.config} update={update} onError={handle} />}
        {(tab === 'users' || tab === 'backup') && result && (
          <div className={`banner ${result.ok ? 'info' : ''}`}>{result.text}</div>
        )}
        {tab === 'users' && <UsersSection onError={handle} />}
        {tab === 'backup' && <BackupSection path={loaded.path} onError={handle} />}
      </div>

      {CONFIG_TABS.includes(tab) && (
        <footer className="savebar">
          <span className="path" title={t.settings.configFile}>
            {loaded.path}
          </span>
          {result && <span className={result.ok ? 'ok' : 'err'}>{result.text}</span>}
          <button className="chip" disabled={!dirty || saving} onClick={() => setDraft(structuredClone(loaded.config))}>
            {t.settings.discard}
          </button>
          <button className="play" disabled={!dirty || saving} onClick={() => void save()}>
            {saving ? t.settings.saving : t.settings.save}
          </button>
        </footer>
      )}
    </div>
  );
}
