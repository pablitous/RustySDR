import { useEffect, useRef, useState } from 'react';
import { ask } from '../ask';
import { locale, useT } from '../i18n';
import { api, type SelcalStatus, type SelcalUse } from './api';
import { Field } from './fields';

const EXAMPLE = `selcal,registration,type,airline
AB-CD,N123XX,B772,United
EFGH,LV-XYZ,A332,Aerolineas Argentinas`;

/** Qué avión tiene cada código SELCAL: la lista base y la propia. Se aplica al momento, sin «Guardar». */
export function SelcalCard() {
  const s = useT().selcal;
  const file = useRef<HTMLInputElement>(null);
  const [status, setStatus] = useState<SelcalStatus | null>(null);
  const [mode, setMode] = useState<SelcalUse>('add');
  const [busy, setBusy] = useState<'base' | 'own' | null>(null);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  const show = (r: SelcalStatus) => {
    setStatus(r);
    if (r.own) setMode(r.own.mode);
  };
  const fail = (e: unknown) => setMsg({ ok: false, text: e instanceof Error ? e.message : String(e) });

  useEffect(() => {
    api.selcal().then(show).catch(fail);
  }, []);

  const run = async (what: 'base' | 'own', work: () => Promise<SelcalStatus>, done: (r: SelcalStatus) => string) => {
    setBusy(what);
    setMsg(null);
    try {
      const r = await work();
      show(r);
      setMsg({ ok: true, text: done(r) });
    } catch (e) {
      fail(e);
    } finally {
      setBusy(null);
    }
  };

  const load = (f: File) =>
    run(
      'own',
      async () => api.selcalLoad(mode, await f.text()),
      (r) => s.loaded(r.own?.aircraft ?? 0) + (r.skipped.length ? ` ${s.skipped(r.skipped)}` : ''),
    );

  const change = (m: SelcalUse) => {
    setMode(m);
    // Con una ya cargada, el cambio vale desde ahora.
    if (status?.own) {
      void run('own', () => api.selcalLoad(m), () => s.changed).then(() => api.selcal().then(show).catch(fail));
    }
  };

  const remove = async () => {
    if (await ask(s.confirmRemove)) void run('own', api.selcalRemove, () => s.removed);
  };

  const base = status?.base;
  const own = status?.own;
  return (
    <section className="card">
      <h2>{s.title}</h2>
      <p className="hint">{s.intro}</p>
      <div className="wsjt-status">
        <span>
          {s.base}:{' '}
          {base
            ? s.baseState(
                base.aircraft.toLocaleString(locale()),
                new Date(base.fetched).toLocaleDateString(locale(), { day: 'numeric', month: 'long', year: 'numeric' }),
              )
            : s.baseMissing}
          {own?.mode === 'replace' && ` ${s.baseUnused}`}
        </span>
        <span>
          {s.own}: {own ? s.ownState(own.aircraft.toLocaleString(locale())) : s.ownMissing}
        </span>
      </div>
      <div className="row">
        <button
          className="chip"
          disabled={!!busy}
          onClick={() => void run('base', api.selcalDownload, (r) => s.updated(r.base?.aircraft ?? 0))}
        >
          {busy === 'base' ? s.updating : s.update}
        </button>
      </div>
      <p className="hint">
        {s.source}{' '}
        <a href="https://github.com/HFAero/HFAero-SELCAL-Database-Releases" target="_blank" rel="noreferrer">
          HFAero
        </a>
        . {s.sourceHint}
      </p>
      <Field label={s.use} hint={s.useHints[mode]}>
        <select value={mode} disabled={!!busy} onChange={(e) => change(e.target.value as SelcalUse)}>
          <option value="add">{s.uses.add}</option>
          <option value="replace">{s.uses.replace}</option>
        </select>
      </Field>
      <div className="row">
        <button className="chip" disabled={!!busy} onClick={() => file.current?.click()}>
          {busy === 'own' ? s.loading : s.load}
        </button>
        {own && (
          <button className="chip" disabled={!!busy} onClick={() => void remove()}>
            {s.remove}
          </button>
        )}
        <input
          ref={file}
          type="file"
          accept=".csv,.txt,text/csv,text/plain"
          hidden
          onChange={(e) => {
            const f = e.target.files?.[0];
            // Para poder elegir el mismo archivo de nuevo, ya corregido.
            e.target.value = '';
            if (f) void load(f);
          }}
        />
      </div>
      {msg && (
        <p className={msg.ok ? 'ok' : 'err'} role="status">
          {msg.text}
        </p>
      )}
      <details>
        <summary>{s.format}</summary>
        <p className="hint">{s.formatHint}</p>
        <pre>{EXAMPLE}</pre>
      </details>
    </section>
  );
}
