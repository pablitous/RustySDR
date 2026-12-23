import { Icon } from '../components/Icon';
import { useT } from '../i18n';
import type { ModeName } from '../protocol';
import { MODE_LABELS } from '../tuning';
import { parseHz, type Config } from './api';
import { Field, NumberInput, Toggle } from './fields';

/** Lo que tiene sentido recibir de un satélite. */
const MODES: ModeName[] = ['meteor', 'sstvfm', 'packet', 'nfm', 'usb', 'cw'];

/** Pases de satélites: cuáles, y si se reciben solos. */
export function SatellitesSection({ config, update }: { config: Config; update: (fn: (c: Config) => void) => void }) {
  const t = useT();
  const s_ = t.satellites;
  const c = config.satellites;
  const reached = (freq: string | number) =>
    config.receiver.some(
      (r) =>
        r.enabled &&
        r.profile.some(
          (p) => Math.abs((parseHz(p.center) ?? Infinity) - (parseHz(freq) ?? 0)) <= ((parseHz(p.sample_rate) ?? 0) / 2) * 0.95,
        ),
    );
  return (
    <>
      <section className="card">
        <div className="card-head">
          <h2>{s_.title}</h2>
          {c.enabled && (
            <a className="chip as-button" href="/satellites" target="rustysdr-satellites">
              {s_.see}
            </a>
          )}
        </div>
        <Toggle label={s_.enable} hint={s_.enableHint} checked={c.enabled} onChange={(v) => update((x) => void (x.satellites.enabled = v))} />
        {c.enabled && !config.server.location && (
          <p className="slot-modes warn">
            {s_.noLocation} <a href="#general">General</a>
          </p>
        )}
        {c.enabled && (
          <>
            <Toggle label={s_.receive} hint={s_.receiveHint} checked={c.receive} onChange={(v) => update((x) => void (x.satellites.receive = v))} />
            {c.receive && (
              <Toggle
                label={t.recordings.force}
                hint={s_.forceHint}
                checked={c.force}
                onChange={(v) => update((x) => void (x.satellites.force = v))}
              />
            )}
            <div className="row">
              <Field label={s_.minElevation} hint={s_.minElevationHint}>
                <NumberInput
                  value={c.min_elevation}
                  min={0}
                  max={80}
                  onChange={(n) =>
                    update((x) => void (x.satellites.min_elevation = Number.isNaN(n) ? 0 : Math.min(80, Math.max(0, Math.round(n)))))
                  }
                />
              </Field>
            </div>
          </>
        )}
      </section>
      {c.enabled && (
        <section className="card">
          <h2>{s_.which}</h2>
          <p className="hint">
            {s_.whichHint}{' '}
            <a href="https://celestrak.org/satcat/search.php" target="_blank" rel="noreferrer">
              Celestrak
            </a>
          </p>
          <div className="slots">
            {c.satellite.map((s, i) => {
              const set = (fn: (s: Config['satellites']['satellite'][number]) => void) => update((x) => fn(x.satellites.satellite[i]));
              return (
                <div className="slot" key={i}>
                  <Field label={t.recordings.name}>
                    <input value={s.name} maxLength={40} onChange={(e) => set((x) => void (x.name = e.target.value))} />
                  </Field>
                  <Field label={s_.norad}>
                    <NumberInput value={s.norad || NaN} min={1} max={99999} onChange={(n) => set((x) => void (x.norad = Number.isNaN(n) ? 0 : Math.round(n)))} />
                  </Field>
                  {c.receive && <Toggle label={s_.receiveThis} checked={s.receive} onChange={(v) => set((x) => void (x.receive = v))} />}
                  <button
                    className="chip danger"
                    onClick={() => update((x) => void x.satellites.satellite.splice(i, 1))}
                    title={t.recordings.removeTask}
                    aria-label={t.recordings.removeTask}
                  >
                    <Icon name="close" size={14} />
                  </button>
                  <div className="downlinks">
                    {s.downlinks.map((d, j) => (
                      <div key={j}>
                        <input
                          value={d.freq}
                          aria-label={t.recordings.freq}
                          className={parseHz(d.freq) === null ? 'bad' : ''}
                          onChange={(e) => set((x) => void (x.downlinks[j].freq = e.target.value))}
                          onBlur={() => /^[\d.,\s]+$/.test(String(d.freq)) && set((x) => void (x.downlinks[j].freq = `${String(d.freq).trim()} MHz`))}
                        />
                        <select
                          value={d.mode}
                          aria-label={t.recordings.mode}
                          onChange={(e) => set((x) => void (x.downlinks[j].mode = e.target.value as ModeName))}
                        >
                          {[...new Set([...MODES, d.mode])].map((m) => (
                            <option key={m} value={m}>
                              {MODE_LABELS[m] ?? m}
                            </option>
                          ))}
                        </select>
                        <button
                          className="chip"
                          title={s_.removeFreq}
                          aria-label={s_.removeFreq}
                          onClick={() => set((x) => void x.downlinks.splice(j, 1))}
                        >
                          <Icon name="close" size={14} />
                        </button>
                        {c.receive && s.receive && parseHz(d.freq) !== null && !reached(d.freq) && <small className="warn">{t.recordings.unreachable}</small>}
                      </div>
                    ))}
                    <button className="chip" onClick={() => set((x) => void x.downlinks.push({ freq: '145.8 MHz', mode: 'nfm' }))}>
                      + {s_.addFreq}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
          <button
            className="chip add"
            onClick={() =>
              update((x) => void x.satellites.satellite.push({ name: '', norad: 0, receive: true, downlinks: [{ freq: '145.8 MHz', mode: 'nfm' }] }))
            }
          >
            + {s_.add}
          </button>
        </section>
      )}
    </>
  );
}
