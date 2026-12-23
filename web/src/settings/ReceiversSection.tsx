import { ask } from '../ask';
import { Fragment, useEffect, useState } from 'react';
import { api, formatHz, parseHz, type Config, type ProfileCfg, type ReceiverCfg } from './api';
import { BackgroundCard } from './BackgroundCard';
import { Field, NumberInput, Toggle } from './fields';
import { SoapyDevice, SoapyExtras, soapyRates, useSoapy } from './SoapyFields';
import { MODE_LABELS } from '../tuning';
import type { ModeName } from '../protocol';
import { t as tNow, useT } from '../i18n';
import { Icon } from '../components/Icon';

/** Tasas de muestreo estables del RTL-SDR (las del medio se evitan porque pierden muestras). */
const RTL_RATES = [
  250_000, 1_024_000, 1_400_000, 1_800_000, 1_920_000, 2_048_000, 2_400_000, 2_560_000, 2_880_000, 3_200_000,
];
const STEPS = [10, 50, 100, 500, 1_000, 2_500, 5_000, 6_250, 8_330, 9_000, 10_000, 12_500, 25_000, 50_000, 100_000];
const MAX_GAIN = 49.6;

type DeviceKind = 'auto' | 'rtlsdr' | 'rtl_tcp' | 'soapy' | 'simulated';
const DEVICE_KINDS: DeviceKind[] = ['auto', 'rtlsdr', 'rtl_tcp', 'soapy', 'simulated'];

function splitDevice(d: string): { kind: DeviceKind; arg: string } {
  const i = d.indexOf(':');
  const k = (i < 0 ? d : d.slice(0, i)).trim().toLowerCase();
  const arg = i < 0 ? '' : d.slice(i + 1);
  if (k === 'rtlsdr' || k === 'rtl-sdr' || k === 'rtl_sdr') return { kind: 'rtlsdr', arg };
  if (k === 'rtl_tcp' || k === 'rtltcp') return { kind: 'rtl_tcp', arg };
  if (k === 'soapy' || k === 'soapysdr') return { kind: 'soapy', arg };
  if (k === 'simulated' || k === 'simulado') return { kind: 'simulated', arg };
  return { kind: 'auto', arg };
}

function joinDevice(kind: DeviceKind, arg: string) {
  return arg.trim() && kind !== 'auto' && kind !== 'simulated' ? `${kind}:${arg.trim()}` : kind;
}

function newId(existing: ReceiverCfg[]) {
  for (let i = existing.length + 1; ; i++) {
    const id = `rx${i}`;
    if (!existing.some((r) => r.id === id)) return id;
  }
}

const newProfile = (): ProfileCfg => ({
  name: tNow().rx.newProfile,
  center: '145 MHz',
  sample_rate: '2.4 MHz',
  mode: 'nfm',
  start_freq: null,
  tuning_step: null,
  gain: null,
  waterfall_min: null,
  waterfall_max: null,
  waterfall_auto: false,
  squelch: null,
});

interface Props {
  config: Config;
  update: (fn: (c: Config) => void) => void;
  modes: string[];
  defaults: ProfileCfg[];
  onError: (e: unknown) => void;
}

export function ReceiversSection({ config, update, modes, defaults, onError }: Props) {
  const t = useT();
  const [detected, setDetected] = useState<number | null>(null);
  const detect = () =>
    api
      .devices()
      .then((d) => setDetected(d.rtlsdr))
      .catch(onError);
  useEffect(() => {
    void detect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <>
      <div className="card detect">
        <span>{detected === null ? t.rx.searching : detected === 0 ? t.rx.noneFound : t.rx.found(detected)}</span>
        <button className="chip" onClick={() => void detect()}>
          {t.rx.searchAgain}
        </button>
      </div>

      {config.receiver.map((r, ri) => (
        <ReceiverCard
          key={ri}
          r={r}
          index={ri}
          total={config.receiver.length}
          update={update}
          modes={modes}
          defaults={defaults}
        />
      ))}

      <button
        className="chip add"
        onClick={() =>
          update((c) =>
            c.receiver.push({
              id: newId(c.receiver),
              name: t.rx.newReceiver,
              enabled: true,
              device: 'auto',
              gain: null,
              ppm: 0,
              bias_tee: false,
              background: { enabled: false, minutes: 10, slot: [] },
              recording: [],
              profile: structuredClone(defaults),
            }),
          )
        }
      >
        + {t.rx.addReceiver}
      </button>
    </>
  );
}

function ReceiverCard({
  r,
  index,
  total,
  update,
  modes,
  defaults,
}: {
  r: ReceiverCfg;
  index: number;
  total: number;
  update: Props['update'];
  modes: string[];
  defaults: ProfileCfg[];
}) {
  const t = useT();
  const x_ = t.rx;
  const missing = defaults.filter((d) => !r.profile.some((p) => p.name === d.name));
  const set = (fn: (r: ReceiverCfg) => void) => update((c) => fn(c.receiver[index]));
  const dev = splitDevice(r.device);
  const isRtl = dev.kind !== 'simulated';
  const isSoapy = dev.kind === 'soapy';
  const soapy = useSoapy(isSoapy ? dev.arg.trim() : null);
  const [minGain, maxGain] = isSoapy ? (soapy.abilities?.gain ?? [0, 100]) : [0, MAX_GAIN];
  const rates = isSoapy ? soapyRates(soapy.abilities) : RTL_RATES;

  return (
    <section className={`card receiver ${r.enabled ? '' : 'disabled'}`}>
      <div className="card-head">
        <h2>{r.name || r.id}</h2>
        <Toggle label={x_.enabled} checked={r.enabled} onChange={(v) => set((x) => void (x.enabled = v))} />
        <button
          className="chip danger"
          disabled={total === 1}
          onClick={async () => {
            if (await ask(x_.confirmDelete(r.name || r.id))) update((c) => void c.receiver.splice(index, 1));
          }}
        >
          {x_.deleteReceiver}
        </button>
      </div>

      <div className="row">
        <Field label={x_.name}>
          <input value={r.name ?? ''} onChange={(e) => set((x) => void (x.name = e.target.value || null))} />
        </Field>
        <Field label={x_.id} hint={x_.idHint}>
          <input value={r.id} onChange={(e) => set((x) => void (x.id = e.target.value.trim()))} />
        </Field>
      </div>

      <h3>{x_.hardware}</h3>
      <div className="row">
        <Field label={x_.device} hint={x_.kinds[dev.kind].hint}>
          <select
            value={dev.kind}
            onChange={(e) => set((x) => void (x.device = joinDevice(e.target.value as DeviceKind, '')))}
          >
            {DEVICE_KINDS.map((k) => (
              <option key={k} value={k}>
                {x_.kinds[k].label}
              </option>
            ))}
          </select>
        </Field>
        {dev.kind === 'rtlsdr' && (
          <Field label={x_.whichRtl} hint={x_.whichRtlHint}>
            <input
              value={dev.arg}
              placeholder="0"
              onChange={(e) => set((x) => void (x.device = joinDevice('rtlsdr', e.target.value)))}
            />
          </Field>
        )}
        {dev.kind === 'rtl_tcp' && (
          <Field label={x_.rtlTcp} hint={x_.rtlTcpHint}>
            <input
              value={dev.arg}
              placeholder="192.168.1.50:1234"
              onChange={(e) => set((x) => void (x.device = joinDevice('rtl_tcp', e.target.value)))}
            />
          </Field>
        )}
      </div>
      {isSoapy && <SoapyDevice r={r} args={dev.arg} soapy={soapy} set={set} />}

      {isRtl && (
        <>
          <div className="row">
            <Toggle
              label={x_.agc}
              checked={r.gain === null}
              onChange={(v) => set((x) => void (x.gain = v ? null : 30))}
              hint={x_.agcHint}
            />
          </div>
          {r.gain !== null && (
            <Field label={x_.gain(r.gain.toFixed(1))} hint={x_.gainHint}>
              <input
                type="range"
                min={minGain}
                max={maxGain}
                step={0.1}
                value={r.gain}
                onChange={(e) => set((x) => void (x.gain = Number(e.target.value)))}
              />
            </Field>
          )}
          <div className="row">
            <Field label={x_.ppm} hint={x_.ppmHint}>
              <NumberInput
                value={r.ppm}
                min={-200}
                max={200}
                step={1}
                onChange={(v) => set((x) => void (x.ppm = Number.isNaN(v) ? 0 : Math.round(v)))}
              />
            </Field>
            <Toggle
              label={x_.biasT}
              checked={r.bias_tee}
              onChange={(v) => set((x) => void (x.bias_tee = v))}
              hint={x_.biasTHint}
            />
          </div>
          {isSoapy && <SoapyExtras r={r} soapy={soapy} set={set} />}
        </>
      )}

      <h3>{x_.profiles}</h3>
      <p className="hint">{x_.profilesHint}</p>
      <div className="profiles">
        <div className="profile-row head" aria-hidden>
          <span>{x_.name}</span>
          <span>{x_.center}</span>
          <span>{x_.bandwidth}</span>
          <span>{x_.startMode}</span>
          <span>{x_.startFreq}</span>
          <span>{x_.step}</span>
          <span />
        </div>
        {r.profile.map((p, pi) => (
          <ProfileRow
            key={pi}
            p={p}
            modes={modes}
            rates={rates}
            gainRange={[minGain, maxGain]}
            first={pi === 0}
            last={pi === r.profile.length - 1}
            only={r.profile.length === 1}
            set={(fn) =>
              set((x) => {
                const before = x.profile[pi].name;
                fn(x.profile[pi]);
                // El segundo plano nombra a los perfiles: si cambia el nombre, lo sigue.
                for (const s of x.background.slot) if (s.profile === before) s.profile = x.profile[pi].name;
              })
            }
            move={(d) =>
              set((x) => {
                const [it] = x.profile.splice(pi, 1);
                x.profile.splice(pi + d, 0, it);
              })
            }
            remove={() =>
              set((x) => {
                x.profile.splice(pi, 1);
                x.background.slot = x.background.slot.filter((s) => x.profile.some((q) => q.name === s.profile));
              })
            }
          />
        ))}
      </div>
      <div className="row">
        <button className="chip add" onClick={() => set((x) => void x.profile.push(newProfile()))}>
          + {x_.addProfile}
        </button>
        <button
          className="chip add"
          disabled={missing.length === 0}
          title={missing.length ? missing.map((m) => m.name).join(', ') : x_.allThere}
          onClick={() => set((x) => void x.profile.push(...structuredClone(missing)))}
        >
          + {x_.addMissing(missing.length)}
        </button>
      </div>

      <BackgroundCard r={r} set={(fn) => set((x) => fn(x.background))} />
    </section>
  );
}

function ProfileRow({
  p,
  modes,
  rates: offered,
  gainRange,
  first,
  last,
  only,
  set,
  move,
  remove,
}: {
  p: ProfileCfg;
  modes: string[];
  rates: number[];
  gainRange: [number, number];
  first: boolean;
  last: boolean;
  only: boolean;
  set: (fn: (p: ProfileCfg) => void) => void;
  move: (d: number) => void;
  remove: () => void;
}) {
  const center = parseHz(p.center);
  const rate = parseHz(p.sample_rate) ?? 0;
  const start = p.start_freq === null || p.start_freq === '' ? null : parseHz(p.start_freq);
  const startBad =
    p.start_freq !== null &&
    p.start_freq !== '' &&
    (start === null || (center !== null && Math.abs(start - center) > rate / 2));
  const rates = offered.includes(rate) ? offered : [...offered, rate].sort((a, b) => a - b);
  const [open, setOpen] = useState(false);
  const t = useT();
  const x_ = t.rx;
  const extras = [
    p.gain !== null && (p.gain === 'auto' ? 'AGC' : `${p.gain} dB`),
    (p.waterfall_min !== null || p.waterfall_max !== null) && x_.levels,
    p.waterfall_auto && x_.autoContrast,
    p.squelch !== null && `squelch ${p.squelch}`,
  ].filter(Boolean);

  return (
    <Fragment>
      <div className="profile-row">
        <label className="cell">
          <span>{x_.name}</span>
          <input
            aria-label={x_.profileName}
            value={p.name}
            onChange={(e) => set((x) => void (x.name = e.target.value))}
          />
        </label>
        <label className="cell">
          <span>{x_.center}</span>
          <span className="freq-field">
            <input
              aria-label={x_.center}
              className={center === null || center === 0 ? 'bad' : ''}
              value={String(p.center)}
              onChange={(e) => set((x) => void (x.center = e.target.value))}
              onBlur={() => center && set((x) => void (x.center = formatHz(center)))}
              title={x_.centerTitle}
            />
            {center !== null && center > 0 && (
              <small>
                {formatHz(center - rate / 2)} – {formatHz(center + rate / 2)}
              </small>
            )}
          </span>
        </label>
        <label className="cell">
          <span>{x_.bandwidth}</span>
          <select
            aria-label={x_.bandwidth}
            value={rate}
            onChange={(e) => set((x) => void (x.sample_rate = formatHz(Number(e.target.value))))}
          >
            {rates.map((r) => (
              <option key={r} value={r}>
                {formatHz(r)}
              </option>
            ))}
          </select>
        </label>
        <label className="cell">
          <span>{x_.startMode}</span>
          <select aria-label={x_.startMode} value={p.mode} onChange={(e) => set((x) => void (x.mode = e.target.value))}>
            {modes.map((m) => (
              <option key={m} value={m}>
                {MODE_LABELS[m as ModeName] ?? m.toUpperCase()}
              </option>
            ))}
          </select>
        </label>
        <label className="cell">
          <span>{x_.startFreq}</span>
          <input
            aria-label={x_.startFreq}
            className={startBad ? 'bad' : ''}
            placeholder={x_.theCenter}
            value={p.start_freq === null ? '' : String(p.start_freq)}
            onChange={(e) => set((x) => void (x.start_freq = e.target.value.trim() === '' ? null : e.target.value))}
            onBlur={() => start && set((x) => void (x.start_freq = formatHz(start)))}
            title={startBad ? x_.startBad : x_.startTitle}
          />
        </label>
        <label className="cell">
          <span>{x_.step}</span>
          <select
            aria-label={t.controls.stepLabel}
            value={p.tuning_step ?? ''}
            onChange={(e) => set((x) => void (x.tuning_step = e.target.value === '' ? null : Number(e.target.value)))}
          >
            <option value="">{x_.auto}</option>
            {STEPS.map((s) => (
              <option key={s} value={s}>
                {formatHz(s)}
              </option>
            ))}
          </select>
        </label>
        <span className="row-actions">
          <button
            className={`chip ${open ? 'active' : ''}`}
            onClick={() => setOpen(!open)}
            aria-expanded={open}
            title={extras.length ? x_.moreWith(extras.join(', ')) : x_.more}
          >
            <Icon name="more" size={14} />
          </button>
          <button className="chip" disabled={first} onClick={() => move(-1)} title={x_.up}>
            <Icon name="up" size={14} />
          </button>
          <button className="chip" disabled={last} onClick={() => move(1)} title={x_.down}>
            <Icon name="down" size={14} />
          </button>
          <button className="chip danger" disabled={only} onClick={remove} title={x_.deleteProfile}>
            <Icon name="close" size={14} />
          </button>
        </span>
      </div>
      {open && <ProfileExtras p={p} gainRange={gainRange} set={set} />}
    </Fragment>
  );
}

/** Opciones avanzadas de un perfil, como en OpenWebRX: ganancia propia, niveles de la cascada y squelch. */
function ProfileExtras({
  p,
  gainRange,
  set,
}: {
  p: ProfileCfg;
  gainRange: [number, number];
  set: (fn: (p: ProfileCfg) => void) => void;
}) {
  const t = useT();
  const x_ = t.rx;
  const gainKind = p.gain === null ? 'inherit' : p.gain === 'auto' ? 'auto' : 'fixed';
  return (
    <div className="profile-extras">
      <Field label={x_.profileGain}>
        <select
          value={gainKind}
          onChange={(e) =>
            set((x) => {
              const v = e.target.value;
              x.gain = v === 'inherit' ? null : v === 'auto' ? 'auto' : 30;
            })
          }
        >
          <option value="inherit">{x_.gainInherit}</option>
          <option value="auto">{x_.gainAuto}</option>
          <option value="fixed">{x_.gainFixed}</option>
        </select>
      </Field>
      {typeof p.gain === 'number' && (
        <Field label={x_.gain(p.gain.toFixed(1))}>
          <input
            type="range"
            min={gainRange[0]}
            max={gainRange[1]}
            step={0.1}
            value={p.gain}
            onChange={(e) => set((x) => void (x.gain = Number(e.target.value)))}
          />
        </Field>
      )}
      <Field label={x_.wfMin} hint={x_.wfMinHint}>
        <NumberInput
          value={p.waterfall_min ?? NaN}
          step={1}
          onChange={(v) => set((x) => void (x.waterfall_min = Number.isNaN(v) ? null : v))}
        />
      </Field>
      <Field label={x_.wfMax} hint={x_.wfMaxHint}>
        <NumberInput
          value={p.waterfall_max ?? NaN}
          step={1}
          onChange={(v) => set((x) => void (x.waterfall_max = Number.isNaN(v) ? null : v))}
        />
      </Field>
      <Field label={x_.squelch} hint={x_.squelchHint}>
        <NumberInput
          value={p.squelch ?? NaN}
          step={1}
          max={0}
          min={-150}
          onChange={(v) => set((x) => void (x.squelch = Number.isNaN(v) ? null : v))}
        />
      </Field>
      <Toggle
        label={x_.wfAuto}
        checked={p.waterfall_auto}
        onChange={(v) => set((x) => void (x.waterfall_auto = v))}
        hint={x_.wfAutoHint}
      />
    </div>
  );
}
