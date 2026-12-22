import { useEffect, useState, type ReactNode } from 'react';
import { api, type AprsCfg, type Config, type MqttCfg, type ReportsCfg, type ReportStatus } from './api';
import { Field, Toggle } from './fields';
import { currentLang, locale, useT } from '../i18n';

type Service = 'pskreporter' | 'wsprnet' | 'aprs' | 'mqtt';

/** Reportes a PSKReporter, WSPRnet, APRS-IS y MQTT. */
export function ReportsSection({
  config,
  saved,
  update,
  onError,
}: {
  config: Config;
  /** Lo que está en uso: el estado solo se muestra de lo que ya se guardó. */
  saved: Config;
  update: (fn: (c: Config) => void) => void;
  onError: (e: unknown) => void;
}) {
  const t = useT().reports;
  const [status, setStatus] = useState<Record<string, ReportStatus>>({});
  const r = config.reports;
  const set = (patch: Partial<ReportsCfg>) => update((c) => void Object.assign(c.reports, patch));
  const setAprs = (patch: Partial<AprsCfg>) => update((c) => void Object.assign(c.reports.aprs, patch));
  const setMqtt = (patch: Partial<MqttCfg>) => update((c) => void Object.assign(c.reports.mqtt, patch));

  useEffect(() => {
    const load = () => api.reports().then(setStatus).catch(onError);
    void load();
    const id = setInterval(() => void load(), 5000);
    return () => clearInterval(id);
  }, [onError, saved]);

  const state = (service: Service): ReactNode => {
    const s = status[service];
    if (!s) return null;
    if (s.error) return <p className="report-state bad">✗ {s.error[currentLang()]}</p>;
    if (!s.last) return <p className="report-state">{t.waiting}</p>;
    const time = new Date(s.last).toLocaleTimeString(locale(), { hour: '2-digit', minute: '2-digit' });
    return <p className="report-state ok">✓ {t.sent(s.sent, time)}</p>;
  };
  const link = (url: string, name: string) => (
    <a href={url} target="_blank" rel="noreferrer">
      {name}
    </a>
  );

  return (
    <>
      <section className="card">
        <h2>{t.title}</h2>
        <p className="hint">{t.intro}</p>
        <div className="row">
          <Field label={t.callsign} hint={t.callsignHint}>
            <input
              value={r.callsign}
              placeholder="N0CALL"
              autoCapitalize="characters"
              onChange={(e) => set({ callsign: e.target.value.trim().toUpperCase() })}
            />
          </Field>
          <Field label={t.locator} hint={config.server.location ? t.locatorAuto : t.locatorHint}>
            <input
              value={r.locator}
              placeholder={config.server.location ? t.fromLocation : 'GF05te'}
              onChange={(e) => set({ locator: e.target.value.trim() })}
            />
          </Field>
        </div>
        <Field label={t.antenna} hint={t.antennaHint}>
          <input value={r.antenna} onChange={(e) => set({ antenna: e.target.value })} />
        </Field>
        <Toggle
          label="PSKReporter"
          checked={r.pskreporter}
          onChange={(v) => set({ pskreporter: v })}
          hint={
            <>
              {t.pskHint} {link('https://pskreporter.info/pskmap.html', 'pskreporter.info')}
            </>
          }
        />
        {state('pskreporter')}
        <Toggle
          label="WSPRnet"
          checked={r.wsprnet}
          onChange={(v) => set({ wsprnet: v })}
          hint={
            <>
              {t.wsprHint} {link('https://www.wsprnet.org/', 'wsprnet.org')}
            </>
          }
        />
        {state('wsprnet')}
      </section>

      <section className="card">
        <h2>APRS-IS</h2>
        <Toggle
          label={t.aprs}
          checked={r.aprs.enabled}
          onChange={(v) => setAprs({ enabled: v })}
          hint={
            <>
              {t.aprsHint} {link('https://aprs.fi/', 'aprs.fi')}
            </>
          }
        />
        {state('aprs')}
        {r.aprs.enabled && (
          <>
            <div className="row">
              <Field label={t.aprsCallsign} hint={t.aprsCallsignHint}>
                <input
                  value={r.aprs.callsign}
                  placeholder={r.callsign || 'N0CALL-10'}
                  onChange={(e) => setAprs({ callsign: e.target.value.trim().toUpperCase() })}
                />
              </Field>
              <Field label={t.passcode} hint={t.passcodeHint}>
                <input
                  value={r.aprs.passcode}
                  inputMode="numeric"
                  autoComplete="off"
                  onChange={(e) => setAprs({ passcode: e.target.value.trim() })}
                />
              </Field>
            </div>
            <Field label={t.server}>
              <input value={r.aprs.server} onChange={(e) => setAprs({ server: e.target.value.trim() })} />
            </Field>
            <Toggle
              label={t.beacon}
              checked={r.aprs.beacon}
              onChange={(v) => setAprs({ beacon: v })}
              hint={t.beaconHint}
            />
          </>
        )}
      </section>

      <section className="card">
        <h2>MQTT</h2>
        <Toggle label={t.mqtt} checked={r.mqtt.enabled} onChange={(v) => setMqtt({ enabled: v })} hint={t.mqttHint} />
        {state('mqtt')}
        {r.mqtt.enabled && (
          <>
            <div className="row">
              <Field label={t.server}>
                <input
                  value={r.mqtt.server}
                  placeholder="localhost:1883"
                  onChange={(e) => setMqtt({ server: e.target.value.trim() })}
                />
              </Field>
              <Field
                label={t.topic}
                hint={
                  <>
                    {t.topicHint} <code>{`${r.mqtt.topic || 'rustysdr'}/ft8`}</code>
                  </>
                }
              >
                <input value={r.mqtt.topic} onChange={(e) => setMqtt({ topic: e.target.value.trim() })} />
              </Field>
            </div>
            <div className="row">
              <Field label={t.user} hint={t.optional}>
                <input
                  value={r.mqtt.user}
                  autoComplete="off"
                  onChange={(e) => setMqtt({ user: e.target.value.trim() })}
                />
              </Field>
              <Field label={t.password} hint={t.optional}>
                <input
                  type="password"
                  value={r.mqtt.password}
                  autoComplete="new-password"
                  onChange={(e) => setMqtt({ password: e.target.value })}
                />
              </Field>
            </div>
          </>
        )}
      </section>
    </>
  );
}
