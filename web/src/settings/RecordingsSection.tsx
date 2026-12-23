import { useState } from 'react';
import { Icon } from '../components/Icon';
import { localTime } from '../format';
import { useT } from '../i18n';
import type { ModeName } from '../protocol';
import { MODE_LABELS } from '../tuning';
import { formatHz, parseHz, WEEK, type Config, type ReceiverCfg, type RecordingCfg } from './api';
import { Field, NumberInput, Toggle } from './fields';

/** Los modos que se escuchan. */
const MODES: ModeName[] = ['nfm', 'am', 'sam', 'usb', 'lsb', 'cw', 'wfm'];

/** Como `Profile::reaches` del servidor. */
const reaches = (r: ReceiverCfg, hz: number) =>
  r.profile.some((p) => Math.abs((parseHz(p.center) ?? Infinity) - hz) <= ((parseHz(p.sample_rate) ?? 0) / 2) * 0.95);

const today = () => new Date().toISOString().slice(0, 10);

/** Qué grabar en el servidor, y cuánto guardar. */
export function RecordingsSection({ config, update }: { config: Config; update: (fn: (c: Config) => void) => void }) {
  const t = useT();
  const r_ = t.recordings;
  const c = config.recordings;
  return (
    <>
      <section className="card">
        <div className="card-head">
          <h2>{r_.title}</h2>
          <a className="chip as-button" href="/recordings" target="rustysdr-recordings">
            {r_.see}
          </a>
        </div>
        <p className="hint">{r_.intro}</p>
        <div className="row">
          <Field label={r_.format} hint={r_.formatHints[c.format]}>
            <select value={c.format} onChange={(e) => update((x) => void (x.recordings.format = e.target.value as typeof c.format))}>
              <option value="opus">Opus (OGG)</option>
              <option value="wav">WAV</option>
            </select>
          </Field>
          <Field label={r_.maxMb} hint={r_.maxMbHint}>
            <NumberInput
              value={c.max_mb}
              min={0}
              onChange={(n) => update((x) => void (x.recordings.max_mb = Number.isNaN(n) ? 0 : Math.max(0, Math.round(n))))}
            />
          </Field>
        </div>
        <Toggle
          label={r_.public}
          hint={r_.publicHint}
          checked={c.public}
          onChange={(v) => update((x) => void (x.recordings.public = v))}
        />
      </section>
      {config.receiver.map((r, i) => (
        <section className="card" key={r.id}>
          <h2>{config.receiver.length > 1 ? r_.whatOn(r.name ?? r.id) : r_.what}</h2>
          {r.recording.length === 0 && <p className="hint">{r_.nothing}</p>}
          <div className="slots">
            {r.recording.map((k, j) => (
              <Task key={j} task={k} receiver={r} set={(fn) => update((x) => fn(x.receiver[i].recording[j], x.receiver[i]))}
                remove={() => update((x) => void x.receiver[i].recording.splice(j, 1))}
              />
            ))}
          </div>
          <button
            className="chip add"
            onClick={() =>
              update(
                (x) =>
                  void x.receiver[i].recording.push({
                    name: r_.newName(x.receiver[i].recording.length + 1),
                    enabled: true,
                    freq: x.receiver[i].profile[0]?.center ?? '98 MHz',
                    mode: x.receiver[i].profile[0]?.mode === 'wfm' ? 'wfm' : 'nfm',
                    from: '00:00',
                    to: '00:00',
                    days: [],
                    on_signal: true,
                    force: false,
                  }),
              )
            }
          >
            + {r_.add}
          </button>
        </section>
      ))}
    </>
  );
}

function Task({
  task: k,
  receiver,
  set,
  remove,
}: {
  task: RecordingCfg;
  receiver: ReceiverCfg;
  set: (fn: (k: RecordingCfg, r: ReceiverCfg) => void) => void;
  remove: () => void;
}) {
  const t = useT();
  const r_ = t.recordings;
  const b_ = t.background;
  const [freq, setFreq] = useState(typeof k.freq === 'number' ? formatHz(k.freq) : k.freq);
  const hz = parseHz(k.freq);
  const allDay = k.from === k.to;
  const repeat = k.date ? 'once' : k.days.length ? 'days' : 'daily';
  return (
    <div className="slot">
      <Field label={r_.name}>
        <input value={k.name} maxLength={60} onChange={(e) => set((x) => void (x.name = e.target.value))} />
      </Field>
      <Field label={r_.freq}>
        <input
          className={hz === null ? 'bad' : ''}
          value={freq}
          placeholder="121.5 MHz"
          onChange={(e) => {
            setFreq(e.target.value);
            // Sin unidad, son MHz: nadie escribe la frecuencia en Hz.
            const typed = /^[\d.,\s]+$/.test(e.target.value) ? `${e.target.value.trim()} MHz` : e.target.value;
            set((x) => void (x.freq = typed));
          }}
          onBlur={() => typeof k.freq === 'string' && setFreq(k.freq)}
        />
      </Field>
      <Field label={r_.mode}>
        <select value={k.mode} onChange={(e) => set((x) => void (x.mode = e.target.value))}>
          {[...new Set([...MODES, k.mode as ModeName])].map((m) => (
            <option key={m} value={m}>
              {MODE_LABELS[m] ?? m}
            </option>
          ))}
        </select>
      </Field>
      <Field label={r_.repeat}>
        <select
          value={repeat}
          onChange={(e) =>
            set((x) => {
              delete x.date;
              x.days = e.target.value === 'days' ? ['sat', 'sun'] : [];
              if (e.target.value === 'once') x.date = today();
            })
          }
        >
          {(['daily', 'days', 'once'] as const).map((v) => (
            <option key={v} value={v}>
              {r_.repeats[v]}
            </option>
          ))}
        </select>
      </Field>
      {k.date && (
        <Field label={r_.date}>
          <input type="date" value={k.date} min={today()} onChange={(e) => e.target.value && set((x) => void (x.date = e.target.value))} />
        </Field>
      )}
      {repeat === 'days' && (
        <div className="field">
          <span>{r_.days}</span>
          <div className="week">
            {WEEK.map((d, i) => (
              <button
                key={d}
                className={`chip ${k.days.includes(d) ? 'active' : ''}`}
                aria-pressed={k.days.includes(d)}
                onClick={() =>
                  set((x) => {
                    const next = WEEK.filter((w) => x.days.includes(w) !== (w === d));
                    // Sin ninguno sería todos los días.
                    if (next.length) x.days = next;
                  })
                }
              >
                {r_.week[i]}
              </button>
            ))}
          </div>
        </div>
      )}
      <Toggle
        label={b_.allDay}
        checked={allDay}
        onChange={(v) => set((x) => void Object.assign(x, v ? { from: '00:00', to: '00:00' } : { from: '20:00', to: '22:00' }))}
      />
      {!allDay &&
        (['from', 'to'] as const).map((key) => (
          <Field key={key} label={b_[key]} hint={b_.local(localTime(k[key]))}>
            <input type="time" value={k[key]} onChange={(e) => e.target.value && set((x) => void (x[key] = e.target.value))} />
          </Field>
        ))}
      <button className="chip danger" onClick={remove} title={r_.removeTask} aria-label={r_.removeTask}>
        <Icon name="close" size={14} />
      </button>
      <div className="slot-more">
        <Toggle label={r_.onSignal} hint={r_.onSignalHint} checked={k.on_signal} onChange={(v) => set((x) => void (x.on_signal = v))} />
        <Toggle label={r_.force} hint={r_.forceHint} checked={k.force} onChange={(v) => set((x) => void (x.force = v))} />
        <Toggle label={r_.enabled} checked={k.enabled} onChange={(v) => set((x) => void (x.enabled = v))} />
      </div>
      {hz !== null && !reaches(receiver, hz) && (
        <p className="slot-modes warn">
          {r_.unreachable}{' '}
          <button
            className="chip"
            onClick={() =>
              set((x, r) => {
                let name = x.name.trim() || formatHz(hz);
                while (r.profile.some((p) => p.name === name)) name += ' 2';
                r.profile.push({
                  name,
                  // Corrido: en el centro exacto los RTL-SDR tienen una señal propia.
                  center: formatHz(hz + 250_000),
                  sample_rate: hz < 30e6 ? '1.024 MHz' : '2.4 MHz',
                  mode: x.mode,
                  start_freq: formatHz(hz),
                  tuning_step: null,
                  gain: null,
                  waterfall_min: null,
                  waterfall_max: null,
                  waterfall_auto: true,
                  squelch: null,
                });
              })
            }
          >
            {r_.makeProfile}
          </button>
        </p>
      )}
    </div>
  );
}
