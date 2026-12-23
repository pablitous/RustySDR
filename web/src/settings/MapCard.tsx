import type { Config } from './api';
import { Field, NumberInput } from './fields';
import { type Provider, usable, useKeys } from '../map/keys';
import { MAP_STYLES, MAP_STYLE_NAMES } from '../map/styles';
import type { MapStyle } from '../protocol';
import { useT } from '../i18n';

const SITES: Record<Provider, [name: string, url: string]> = {
  carto: ['carto.com', 'https://carto.com/basemaps/apikey/'],
  stadia: ['stadiamaps.com', 'https://client.stadiamaps.com/'],
};

/** El mapa: cuál se ve de entrada, cuánto dura cada estación y las claves de los servicios que la piden. */
export function MapCard({ config, update }: { config: Config; update: (fn: (c: Config) => void) => void }) {
  const g = useT().general;
  const d = config.decoders;
  const keys = useKeys({ carto: d.carto_key ?? '', stadia: d.stadia_key ?? '' }, 600);
  const keyField = (who: Provider) => {
    const state = keys[who];
    const [name, url] = SITES[who];
    return (
      <Field
        label={g.mapKeys[who]}
        hint={
          <>
            <span
              className={`key-state ${state === 'valid' ? 'ok' : state === 'invalid' || state === 'unknown' ? 'bad' : ''}`}
              role="status"
            >
              {g.mapKeyStates[state]}
            </span>{' '}
            {g.mapKeyFree}{' '}
            <a href={url} target="_blank" rel="noreferrer">
              {name}
            </a>
          </>
        }
      >
        <input
          value={d[`${who}_key`] ?? ''}
          autoComplete="off"
          spellCheck={false}
          onChange={(e) => update((c) => void (c.decoders[`${who}_key`] = e.target.value.trim()))}
        />
      </Field>
    );
  };
  return (
    <section className="card">
      <h2>{g.map}</h2>
      <div className="row">
        <Field label={g.mapStyle} hint={g.mapStyleHint}>
          <select
            value={d.map_style}
            onChange={(e) => update((c) => void (c.decoders.map_style = e.target.value as MapStyle))}
          >
            {/* El que está puesto se ve siempre, aunque le falte la clave. */}
            {MAP_STYLE_NAMES.filter((s) => s === d.map_style || usable(s, keys)).map((s) => (
              <option key={s} value={s}>
                {MAP_STYLES[s].label}
                {!usable(s, keys) && ` (${g.mapNoKey})`}
              </option>
            ))}
          </select>
        </Field>
        <Field label={g.mapHours} hint={g.mapHoursHint}>
          <NumberInput
            value={d.map_hours}
            min={1}
            max={720}
            onChange={(v) => update((c) => void (c.decoders.map_hours = v))}
          />
        </Field>
      </div>
      <p className="hint">{g.mapKeysHint}</p>
      <div className="row">
        {keyField('carto')}
        {keyField('stadia')}
      </div>
    </section>
  );
}
