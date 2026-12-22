import { useEffect, useState } from 'react';
import { parseHz, type BackgroundCfg, type ProfileCfg, type ReceiverCfg } from './api';
import { Field, NumberInput, Toggle } from './fields';
import type { Bandplan } from '../protocol';
import { MODE_LABELS } from '../tuning';
import { useT } from '../i18n';
import { Icon } from '../components/Icon';

/** Modos que ponen estaciones en el mapa (como `DigitalMode::maps` del servidor). */
const MAP_MODES = [
  'ft8', 'ft4', 'wspr', 'jt65', 'jt9', 'q65', 'fst4', 'fst4w', 'msk144', 'js8', 'packet', 'ais', 'adsb', 'uat', 'vdl2', 'hfdl',
  'dsc', 'dscvhf',
] as const;
/** Los que guardan imágenes también sirven sin nadie mirando. */
const IMAGE_MODES = ['sstv', 'sstvlsb', 'sstvfm', 'fax', 'meteor'];
const isMapMode = (m: string) => (MAP_MODES as readonly string[]).includes(m);

/** Lo que se decodificaría en un perfil. */
function modesFor(p: ProfileCfg, wholeBand: boolean, plan: Bandplan | null): string[] {
  const found = new Set<string>();
  if (isMapMode(p.mode) || IMAGE_MODES.includes(p.mode)) found.add(p.mode);
  const center = parseHz(p.center);
  const half = ((parseHz(p.sample_rate) ?? 0) / 2) * 0.95;
  if (wholeBand && center !== null)
    for (const m of plan?.marks ?? [])
      if (m.dial && isMapMode(m.mode) && Math.abs(m.freq_hz - center) + 3000 <= half) found.add(m.mode);
  return [...found];
}

/** Una hora UTC («HH:MM») en la hora de quien mira. */
function localTime(utc: string) {
  const [h, m] = utc.split(':').map(Number);
  const d = new Date();
  d.setUTCHours(h, m, 0, 0);
  const two = (n: number) => String(n).padStart(2, '0');
  return `${two(d.getHours())}:${two(d.getMinutes())}`;
}

/** Decodificación en segundo plano de un receptor. */
export function BackgroundCard({ r, set }: { r: ReceiverCfg; set: (fn: (b: BackgroundCfg) => void) => void }) {
  const t = useT();
  const b_ = t.background;
  const b = r.background;
  const [plan, setPlan] = useState<Bandplan | null>(null);
  useEffect(() => {
    if (!b.enabled) return;
    fetch('/api/v2/bandplan')
      .then((res) => (res.ok ? (res.json() as Promise<Bandplan>) : null))
      .then(setPlan)
      .catch(() => setPlan(null));
  }, [b.enabled]);

  const useful = r.profile.filter((p) => modesFor(p, true, plan).length > 0);
  const nextProfile = useful.find((p) => !b.slot.some((s) => s.profile === p.name)) ?? useful[0];

  return (
    <>
      <h3>{b_.title}</h3>
      <Toggle
        label={b_.enable}
        checked={b.enabled}
        onChange={(v) => set((x) => void (x.enabled = v))}
        hint={b_.enableHint}
      />
      {b.enabled && (
        <>
          <div className="slots">
            {b.slot.map((s, i) => {
              const p = r.profile.find((q) => q.name === s.profile);
              const modes = p ? modesFor(p, s.whole_band, plan) : [];
              const allDay = s.from === s.to;
              const options = p && !useful.includes(p) ? [p, ...useful] : useful;
              return (
                <div className="slot" key={i}>
                  <Field label={b_.profile}>
                    <select value={s.profile} onChange={(e) => set((x) => void (x.slot[i].profile = e.target.value))}>
                      {options.map((o) => (
                        <option key={o.name}>{o.name}</option>
                      ))}
                    </select>
                  </Field>
                  <Toggle
                    label={b_.allDay}
                    checked={allDay}
                    onChange={(v) =>
                      set((x) => void Object.assign(x.slot[i], v ? { from: '00:00', to: '00:00' } : { from: '10:00', to: '22:00' }))
                    }
                  />
                  {!allDay && (
                    <>
                      <Field label={b_.from} hint={b_.local(localTime(s.from))}>
                        <input
                          type="time"
                          value={s.from}
                          onChange={(e) => e.target.value && set((x) => void (x.slot[i].from = e.target.value))}
                        />
                      </Field>
                      <Field label={b_.to} hint={b_.local(localTime(s.to))}>
                        <input
                          type="time"
                          value={s.to}
                          onChange={(e) => e.target.value && set((x) => void (x.slot[i].to = e.target.value))}
                        />
                      </Field>
                    </>
                  )}
                  <Toggle
                    label={b_.wholeBand}
                    checked={s.whole_band}
                    onChange={(v) => set((x) => void (x.slot[i].whole_band = v))}
                  />
                  <button
                    className="chip danger"
                    onClick={() => set((x) => void x.slot.splice(i, 1))}
                    title={b_.remove}
                    aria-label={b_.remove}
                  >
                    <Icon name="close" size={14} />
                  </button>
                  <small className="hint slot-modes">
                    {modes.length
                      ? b_.decodes(modes.map((m) => MODE_LABELS[m as keyof typeof MODE_LABELS]).join(', '))
                      : b_.nothing}
                  </small>
                </div>
              );
            })}
          </div>
          <button
            className="chip add"
            disabled={!nextProfile}
            onClick={() =>
              nextProfile &&
              set((x) => void x.slot.push({ profile: nextProfile.name, from: '00:00', to: '00:00', whole_band: true }))
            }
          >
            + {b_.add}
          </button>
          {b.slot.length > 1 && (
            <Field label={b_.minutes} hint={b_.minutesHint}>
              <NumberInput
                value={b.minutes}
                min={2}
                max={720}
                onChange={(v) => set((x) => void (x.minutes = Number.isNaN(v) ? 10 : Math.round(v)))}
              />
            </Field>
          )}
        </>
      )}
    </>
  );
}
