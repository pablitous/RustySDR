import { ask } from '../ask';
import { useState } from 'react';
import { useT } from '../i18n';
import { clearStatistics } from '../statistics';
import type { Config } from './api';
import { Field, NumberInput, Toggle } from './fields';

/** Prender las estadísticas, quién las ve y cuánto se guarda. */
export function StatisticsCard({ config, update }: { config: Config; update: (fn: (c: Config) => void) => void }) {
  const t = useT();
  const s_ = t.statistics;
  const c = config.statistics;
  const [result, setResult] = useState<string | null>(null);
  const clear = async () => {
    if (!(await ask(s_.confirmClear))) return;
    clearStatistics()
      .then(() => setResult(s_.cleared))
      .catch((e: Error) => setResult(e.message));
  };
  return (
    <section className="card">
      <div className="card-head">
        <h2>{s_.title}</h2>
        <a className="chip as-button" href="/statistics" target="rustysdr-statistics">
          {s_.see}
        </a>
      </div>
      <Toggle label={s_.enable} hint={s_.enableHint} checked={c.enabled} onChange={(v) => update((x) => void (x.statistics.enabled = v))} />
      {c.enabled && (
        <>
          <Toggle label={s_.public} hint={s_.publicHint} checked={c.public} onChange={(v) => update((x) => void (x.statistics.public = v))} />
          <Field label={s_.keep} hint={s_.keepHint}>
            <NumberInput
              value={c.keep_days}
              min={0}
              onChange={(n) => update((x) => void (x.statistics.keep_days = Number.isNaN(n) ? 0 : Math.max(0, Math.round(n))))}
            />
          </Field>
        </>
      )}
      <div>
        <button className="chip" onClick={clear}>
          {s_.clear}
        </button>{' '}
        {result && <small className="hint">{result}</small>}
      </div>
    </section>
  );
}
