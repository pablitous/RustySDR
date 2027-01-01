import { ask } from '../ask';
import { useCallback, useEffect, useState } from 'react';
import { api, type AccessCfg, type Config, type Visitors } from './api';
import { Field, NumberInput, Toggle } from './fields';
import { formatMHz, localTime } from '../format';
import { MODE_LABELS } from '../tuning';
import type { ModeName } from '../protocol';
import { locale, useT } from '../i18n';

/** Quién está conectado, direcciones bloqueadas, límites y avisos. */
export function VisitorsSection({
  config,
  update,
  onError,
}: {
  config: Config;
  update: (fn: (c: Config) => void) => void;
  onError: (e: unknown) => void;
}) {
  const t = useT();
  const v_ = t.visitors;
  const [data, setData] = useState<Visitors | null>(null);
  const [net, setNet] = useState('');
  const [note, setNote] = useState('');
  const [hours, setHours] = useState(0);
  const [notice, setNotice] = useState('');
  const [sent, setSent] = useState(false);
  const a = config.access;
  const set = (patch: Partial<AccessCfg>) => update((c) => void Object.assign(c.access, patch));

  const load = useCallback(() => api.visitors().then(setData).catch(onError), [onError]);
  useEffect(() => {
    void load();
    const id = setInterval(() => void load(), 5000);
    return () => clearInterval(id);
  }, [load]);

  const when = (ms: number) => new Date(ms).toLocaleString(locale(), { dateStyle: 'short', timeStyle: 'short' });
  const limit = (key: 'max_clients' | 'idle_minutes' | 'max_per_ip' | 'session_minutes', max: number, hint = '') => (
    <Field label={v_[key]} hint={`${hint} ${v_.noLimit}`.trim()}>
      <NumberInput
        value={a[key]}
        min={0}
        max={max}
        onChange={(n) => set({ [key]: Number.isNaN(n) ? 0 : Math.max(0, Math.round(n)) })}
      />
    </Field>
  );

  return (
    <>
      <section className="card">
        <h2>
          {v_.connected}
          {data && ` (${data.clients.length})`}
        </h2>
        {data?.clients.length === 0 && <p className="hint">{v_.nobody}</p>}
        <ul className="user-list visitor-list">
          {data?.clients.map((c) => (
            <li key={c.id}>
              <span>
                <code>{c.ip}</code> {c.name ?? c.user}
                {c.user && <em className="badge">{v_.admin}</em>}
                <small className="hint">
                  {c.freq > 0 && `${c.receiver} · ${formatMHz(c.freq)} MHz · ${MODE_LABELS[c.mode as ModeName] ?? c.mode} · `}
                  {c.audio ? `${v_.listening} · ` : ''}
                  {v_.since(when(c.since))}
                </small>
              </span>
              <span className="row-actions">
                <button className="chip" onClick={() => void api.kick(c.id).then(setData).catch(onError)}>
                  {v_.kick}
                </button>
                <button
                  className="chip danger"
                  onClick={async () => {
                    if (await ask(v_.confirmBan(c.ip)))
                      void api.ban(c.ip, c.name ?? '', null).then(setData).catch(onError);
                  }}
                >
                  {v_.ban}
                </button>
              </span>
            </li>
          ))}
        </ul>
      </section>

      <section className="card">
        <h2>{v_.banned}</h2>
        <p className="hint">{v_.bannedHint}</p>
        <ul className="user-list visitor-list">
          {data?.bans.map((b) => (
            <li key={b.net}>
              <span>
                <code>{b.net}</code> {b.note}
                <small className="hint">
                  {v_.since(when(b.since))}
                  {b.until ? ` · ${v_.until(when(b.until))}` : ''}
                </small>
              </span>
              <button className="chip" onClick={() => void api.unban(b.net).then(setData).catch(onError)}>
                {v_.unban}
              </button>
            </li>
          ))}
        </ul>
        <form
          className="row"
          onSubmit={(e) => {
            e.preventDefault();
            api
              .ban(net, note, hours || null)
              .then((d) => {
                setData(d);
                setNet('');
                setNote('');
              })
              .catch(onError);
          }}
        >
          <Field label={v_.address} hint={v_.addressHint}>
            <input value={net} required placeholder="203.0.113.7" onChange={(e) => setNet(e.target.value)} />
          </Field>
          <Field label={v_.note}>
            <input value={note} maxLength={200} onChange={(e) => setNote(e.target.value)} />
          </Field>
          <Field label={v_.howLong}>
            <select value={hours} onChange={(e) => setHours(Number(e.target.value))}>
              <option value={0}>{v_.forever}</option>
              {[1, 24, 24 * 7, 24 * 30].map((h) => (
                <option key={h} value={h}>
                  {h < 24 ? v_.hours(h) : v_.days(h / 24)}
                </option>
              ))}
            </select>
          </Field>
          <button className="chip danger align-end">{v_.ban}</button>
        </form>
      </section>

      <section className="card">
        <h2>{v_.rules}</h2>
        <p className="hint">{v_.rulesHint}</p>
        <div className="row">
          <Field label={v_.profileChange} hint={v_.profileChangeHint}>
            <select
              value={a.profile_change}
              onChange={(e) => set({ profile_change: e.target.value as AccessCfg['profile_change'] })}
            >
              {(['everyone', 'alone', 'users'] as const).map((k) => (
                <option key={k} value={k}>
                  {v_.profileChanges[k]}
                </option>
              ))}
            </select>
          </Field>
          <Field label={v_.waterfall} hint={v_.waterfallHint}>
            <select value={a.waterfall} onChange={(e) => set({ waterfall: e.target.value as AccessCfg['waterfall'] })}>
              {(['full', 'reduced', 'minimal'] as const).map((k) => (
                <option key={k} value={k}>
                  {v_.waterfalls[k]}
                </option>
              ))}
            </select>
          </Field>
          <Field label={v_.listenPassword} hint={v_.listenPasswordHint}>
            <input
              value={a.password}
              maxLength={100}
              autoComplete="off"
              spellCheck={false}
              onChange={(e) => set({ password: e.target.value })}
            />
          </Field>
        </div>
        <Toggle label={v_.reset} checked={a.reset_profile} onChange={(v) => set({ reset_profile: v })} hint={v_.resetHint} />
        <Toggle label={v_.hoursOn} checked={a.hours} onChange={(v) => set({ hours: v })} hint={v_.hoursOnHint} />
        {a.hours && (
          <div className="row">
            {(['hours_from', 'hours_to'] as const).map((k) => (
              <Field key={k} label={k === 'hours_from' ? v_.from : v_.to} hint={t.background.local(localTime(a[k]))}>
                <input type="time" value={a[k]} onChange={(e) => e.target.value && set({ [k]: e.target.value })} />
              </Field>
            ))}
          </div>
        )}
        <Field label={v_.welcome} hint={v_.welcomeHint}>
          <textarea rows={3} maxLength={2000} value={a.welcome} onChange={(e) => set({ welcome: e.target.value })} />
        </Field>
      </section>

      <section className="card">
        <h2>{v_.limits}</h2>
        <p className="hint">{v_.limitsHint}</p>
        <div className="row">
          {limit('max_clients', 1000)}
          {limit('idle_minutes', 1440, v_.idleHint)}
          {limit('max_per_ip', 100)}
          {limit('session_minutes', 1440)}
        </div>
        <Toggle label={v_.proxy} checked={a.trust_proxy} onChange={(v) => set({ trust_proxy: v })} hint={v_.proxyHint} />
      </section>

      <section className="card">
        <h2>{v_.chat}</h2>
        <Toggle label={v_.chatOn} checked={a.chat} onChange={(v) => set({ chat: v })} hint={v_.chatHint} />
        <Toggle
          label={v_.showTuning}
          checked={a.show_tuning}
          onChange={(v) => set({ show_tuning: v })}
          hint={v_.showTuningHint}
        />
        <form
          className="row"
          onSubmit={(e) => {
            e.preventDefault();
            api
              .announce(notice)
              .then(() => {
                setNotice('');
                setSent(true);
                setTimeout(() => setSent(false), 3000);
              })
              .catch(onError);
          }}
        >
          <Field label={v_.notice} hint={v_.noticeHint}>
            <input value={notice} required maxLength={400} onChange={(e) => setNotice(e.target.value)} />
          </Field>
          <button className="chip align-end">{sent ? v_.sent : v_.send}</button>
          <button
            type="button"
            className="chip danger align-end"
            onClick={async () => {
              if (await ask(v_.confirmClear)) api.clearChat().catch(onError);
            }}
          >
            {v_.clear}
          </button>
        </form>
      </section>
    </>
  );
}
