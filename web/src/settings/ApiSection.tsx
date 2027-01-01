import { useCallback, useEffect, useState } from 'react';
import { ask } from '../ask';
import { locale, useT } from '../i18n';
import { api, type ApiKeyInfo, type ApiKeySettings, type Config } from './api';
import { Field, NumberInput, Toggle } from './fields';

const NEW: ApiKeySettings = { name: '', per_minute: 60, per_day: 1000 };
const complete = (k: ApiKeySettings) => k.name.trim() !== '' && [k.per_minute, k.per_day].every((n) => Number.isInteger(n) && n >= 0);

/** La API para otros programas: qué se comparte, las claves y cómo se usa. */
export function ApiSection({
  config,
  saved,
  update,
  onError,
}: {
  config: Config;
  saved: Config;
  update: (fn: (c: Config) => void) => void;
  onError: (e: unknown) => void;
}) {
  const t = useT();
  const a_ = t.api;
  const [keys, setKeys] = useState<ApiKeyInfo[] | null>(null);
  const [draft, setDraft] = useState(NEW);
  /** La clave recién creada: el servidor no la vuelve a mostrar. */
  const [fresh, setFresh] = useState<{ id: string; key: string } | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const a = config.api;

  const load = useCallback(() => {
    api
      .apiKeys()
      .then((r) => setKeys(r.keys))
      .catch(onError);
  }, [onError]);
  useEffect(load, [load]);

  const when = (ms: number) => new Date(ms).toLocaleString(locale(), { dateStyle: 'short', timeStyle: 'short' });

  return (
    <>
      <section className="card">
        <h2>{a_.title}</h2>
        <p className="hint">{a_.intro}</p>
        <Toggle label={a_.enabled} checked={a.enabled} onChange={(v) => update((c) => void (c.api.enabled = v))} />
        <h3>{a_.what}</h3>
        <Toggle label={a_.ships} checked={a.ships} onChange={(v) => update((c) => void (c.api.ships = v))} hint={a_.shipsHint} />
      </section>

      <section className="card">
        <h2>{a_.keys}</h2>
        <p className="hint">{a_.keysHint}</p>
        {fresh && (
          <div className="new-key">
            <strong>{a_.copyNow}</strong>
            <code>{fresh.key}</code>
            <button className="chip" onClick={() => setFresh(null)}>
              {a_.copied}
            </button>
          </div>
        )}
        {keys?.length === 0 && <p className="hint">{a_.none}</p>}
        <ul className="user-list">
          {keys?.map((k) =>
            editing === k.id ? (
              <li key={k.id}>
                <KeyForm
                  initial={k}
                  button={a_.save}
                  onCancel={() => setEditing(null)}
                  onSubmit={(s) =>
                    api
                      .changeApiKey(k.id, s)
                      .then((r) => {
                        setKeys(r.keys);
                        setEditing(null);
                      })
                      .catch(onError)
                  }
                />
              </li>
            ) : (
              <li key={k.id}>
                <span>
                  {k.name} <code>rsdr_{k.id}_…</code>
                  <small className="hint">
                    {[a_.limits(k.per_minute, k.per_day), a_.today(k.today), k.last !== null && a_.last(when(k.last))]
                      .filter(Boolean)
                      .join(' · ')}
                  </small>
                </span>
                <span className="key-actions">
                  <button className="chip" onClick={() => setEditing(k.id)}>
                    {a_.edit}
                  </button>
                  <button
                    className="chip danger"
                    onClick={async () => {
                      if (!(await ask(a_.confirmDelete(k.name)))) return;
                      api
                        .removeApiKey(k.id)
                        .then((r) => {
                          setKeys(r.keys);
                          if (fresh?.id === k.id) setFresh(null);
                        })
                        .catch(onError);
                    }}
                  >
                    {a_.delete}
                  </button>
                </span>
              </li>
            ),
          )}
        </ul>
        <h3>{a_.newKey}</h3>
        <KeyForm
          key={keys?.length ?? 0}
          initial={draft}
          button={a_.create}
          onSubmit={(s) =>
            api
              .createApiKey(s)
              .then((r) => {
                setDraft({ ...s, name: '' });
                setKeys(r.keys);
                setFresh({ id: r.key.split('_')[1], key: r.key });
              })
              .catch(onError)
          }
        />
      </section>

      <HowTo on={saved.api.enabled} ships={saved.api.ships} apiKey={fresh?.key} />
    </>
  );
}

function KeyForm({
  initial,
  button,
  onSubmit,
  onCancel,
}: {
  initial: ApiKeySettings;
  button: string;
  onSubmit: (s: ApiKeySettings) => void;
  onCancel?: () => void;
}) {
  const a_ = useT().api;
  const [k, setK] = useState<ApiKeySettings>({
    name: initial.name,
    per_minute: initial.per_minute,
    per_day: initial.per_day,
  });
  return (
    <form
      className="row"
      onSubmit={(e) => {
        e.preventDefault();
        if (complete(k)) onSubmit(k);
      }}
    >
      <Field label={a_.name} hint={a_.nameHint}>
        <input value={k.name} required maxLength={60} onChange={(e) => setK({ ...k, name: e.target.value })} />
      </Field>
      <Field label={a_.perMinute} hint={a_.noLimit}>
        <NumberInput value={k.per_minute} min={0} max={100_000} onChange={(v) => setK({ ...k, per_minute: v })} />
      </Field>
      <Field label={a_.perDay} hint={a_.noLimit}>
        <NumberInput value={k.per_day} min={0} max={10_000_000} onChange={(v) => setK({ ...k, per_day: v })} />
      </Field>
      <button className="chip align-end" disabled={!complete(k)}>
        {button}
      </button>
      {onCancel && (
        <button type="button" className="chip align-end" onClick={onCancel}>
          {a_.cancel}
        </button>
      )}
    </form>
  );
}

/** Lo que tiene que saber quien recibe una clave. */
function HowTo({ on, ships, apiKey }: { on: boolean; ships: boolean; apiKey?: string }) {
  const a_ = useT().api;
  const url = `${location.origin}/api/public/v1/ships`;
  const key = apiKey ?? a_.yourKey;
  const answer = {
    time: 1798822800000,
    count: 1,
    ships: [
      {
        mmsi: '701000001',
        name: 'EJEMPLO',
        lat: -34.5,
        lon: -58.3,
        course: 120,
        speed_kn: 10.2,
        heading: 118,
        ship_type: 70,
        status: 0,
        destination: 'BUENOS AIRES',
        last_seen: 1798822795000,
      },
    ],
  };
  return (
    <section className="card api-help">
      <h2>{a_.howTo}</h2>
      {!(on && ships) && <p className="hint">{a_.notYet}</p>}
      <p>{a_.auth}</p>
      <pre>{`curl -H "Authorization: Bearer ${key}" \\\n  "${url}"`}</pre>
      <p>{a_.sameAs}</p>
      <pre>{`const r = await fetch('${url}?minutes=30', {\n  headers: { 'X-API-Key': '${key}' },\n});\nconst { ships } = await r.json();`}</pre>
      <p>{a_.minutes}</p>
      <h3>{a_.answer}</h3>
      <pre>{JSON.stringify(answer, null, 2)}</pre>
      <p>{a_.fields}</p>
      <h3>{a_.errors}</h3>
      <ul>
        {Object.entries(a_.codes).map(([code, text]) => (
          <li key={code}>
            <code>{code}</code> {text}
          </li>
        ))}
      </ul>
      <p className="hint">{a_.address}</p>
    </section>
  );
}
