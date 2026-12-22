import { useEffect, useState } from 'react';
import { api, type ReceiverCfg, type SoapyAbilities, type SoapyFound } from './api';
import { Field } from './fields';
import { useT } from '../i18n';

/** Anchos de banda para ofrecer cuando el equipo acepta cualquiera dentro de un rango. */
const COMMON = [
  0.25, 0.5, 1, 1.024, 1.4, 1.8, 1.92, 2.048, 2.4, 2.56, 2.88, 3.2, 4, 5, 6, 8, 10, 12, 16, 20,
].map((m) => m * 1e6);

/** Los anchos de banda que se pueden pedir: los del equipo y los menores, que salen por remuestreo. */
export function soapyRates(a: SoapyAbilities | null): number[] {
  if (!a?.rates.length) return COMMON;
  const max = Math.max(...a.rates.map((r) => r[1]));
  const own = a.rates.flat().filter((r) => r >= 250_000 && r <= 20e6);
  return [...new Set([...COMMON.filter((r) => r <= max), ...own])].sort((x, y) => x - y);
}

/** Lo que ofrece el equipo elegido (null mientras no se sabe). */
export function useSoapy(args: string | null) {
  const [state, setState] = useState<{ abilities: SoapyAbilities | null; error: string | null; busy: boolean }>({
    abilities: null,
    error: null,
    busy: false,
  });
  useEffect(() => {
    if (!args) {
      setState({ abilities: null, error: null, busy: false });
      return;
    }
    let live = true;
    setState({ abilities: null, error: null, busy: true });
    // Se espera un momento por si todavía lo están escribiendo.
    const id = setTimeout(() => {
      api
        .soapyAbilities(args)
        .then((abilities) => live && setState({ abilities, error: null, busy: false }))
        .catch((e: Error) => live && setState({ abilities: null, error: e.message, busy: false }));
    }, 700);
    return () => {
      live = false;
      clearTimeout(id);
    };
  }, [args]);
  return state;
}

const parseSettings = (text: string) =>
  Object.fromEntries(
    text
      .split('\n')
      .map((l) => l.split('='))
      .filter((p) => p.length > 1 && p[0].trim())
      .map(([k, ...v]) => [k.trim(), v.join('=').trim()]),
  );

interface Props {
  r: ReceiverCfg;
  args: string;
  soapy: ReturnType<typeof useSoapy>;
  set: (fn: (r: ReceiverCfg) => void) => void;
}

/** Elección del equipo de SoapySDR y de su antena. */
export function SoapyDevice({ args, soapy, r, set }: Props) {
  const x = useT().soapy;
  const [found, setFound] = useState<SoapyFound[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const search = () => {
    setFound(null);
    setError(null);
    api
      .soapyFind()
      .then(setFound)
      .catch((e: Error) => {
        setFound([]);
        setError(e.message);
      });
  };
  useEffect(search, []);
  const { abilities } = soapy;
  const antennas = abilities?.antennas ?? [];
  const pick = (v: string) =>
    set((c) => {
      c.device = v ? `soapy:${v}` : 'soapy';
      // Son del equipo anterior.
      c.antenna = null;
      delete c.gains;
      delete c.settings;
    });

  return (
    <>
      <div className="row">
        <Field label={x.which} hint={found === null ? x.searching : (error ?? x.found(found.length))}>
          <select value={found?.some((f) => f.args === args) ? args : ''} onChange={(e) => pick(e.target.value)}>
            <option value="">{x.choose}</option>
            {found?.map((f) => (
              <option key={f.args} value={f.args}>
                {f.label}
              </option>
            ))}
          </select>
        </Field>
        <Field label={x.args} hint={x.argsHint}>
          <input
            value={args}
            placeholder="driver=airspy"
            onChange={(e) => set((c) => void (c.device = e.target.value.trim() ? `soapy:${e.target.value}` : 'soapy'))}
          />
        </Field>
        {(antennas.length > 1 || r.antenna) && (
          <Field label={x.antenna}>
            <select value={r.antenna ?? ''} onChange={(e) => set((c) => void (c.antenna = e.target.value || null))}>
              <option value="">{x.antennaDefault}</option>
              {[...new Set([...antennas, ...(r.antenna ? [r.antenna] : [])])].map((a) => (
                <option key={a}>{a}</option>
              ))}
            </select>
          </Field>
        )}
      </div>
      <div className="row">
        <button className="chip" disabled={found === null} onClick={search}>
          {x.again}
        </button>
        <span className="hint" role="status">
          {soapy.busy ? x.reading : soapy.error ? x.unknown(soapy.error) : abilities?.hardware}
        </span>
      </div>
    </>
  );
}

/** Ganancia de cada etapa y opciones propias del equipo. */
export function SoapyExtras({ r, soapy, set }: Omit<Props, 'args'>) {
  const x = useT().soapy;
  const [text, setText] = useState(() =>
    Object.entries(r.settings ?? {})
      .map(([k, v]) => `${k}=${v}`)
      .join('\n'),
  );
  // Al elegir otro equipo se vacían.
  useEffect(() => {
    if (!r.settings) setText((t) => (Object.keys(parseSettings(t)).length ? '' : t));
  }, [r.settings]);
  const stages = soapy.abilities?.stages ?? [];

  return (
    <>
      {stages.length > 1 && (
        <div className="stages">
          {stages.map((s) => {
            const v = r.gains?.[s.name];
            const put = (db: number | undefined) =>
              set((c) => {
                const g = { ...c.gains };
                if (db === undefined) delete g[s.name];
                else g[s.name] = db;
                c.gains = Object.keys(g).length ? g : undefined;
              });
            return (
              <div key={s.name} className="stage">
                <label>
                  <input
                    type="checkbox"
                    checked={v !== undefined}
                    onChange={(e) => put(e.target.checked ? Math.round((s.min + s.max) / 2) : undefined)}
                  />
                  <span>{x.stage(s.name, v)}</span>
                </label>
                <input
                  type="range"
                  aria-label={s.name}
                  disabled={v === undefined}
                  min={s.min}
                  max={s.max}
                  step={1}
                  value={v ?? (s.min + s.max) / 2}
                  onChange={(e) => put(Number(e.target.value))}
                />
              </div>
            );
          })}
          <small className="hint">{x.stagesHint}</small>
        </div>
      )}
      <Field label={x.settings} hint={x.settingsHint}>
        <textarea
          rows={2}
          value={text}
          placeholder="rfnotch_ctrl=true"
          spellCheck={false}
          onChange={(e) => {
            setText(e.target.value);
            const v = parseSettings(e.target.value);
            set((c) => void (c.settings = Object.keys(v).length ? v : undefined));
          }}
        />
      </Field>
    </>
  );
}
