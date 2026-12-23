import { StatisticsCard } from './StatisticsCard';
import { Suspense, lazy, useState } from 'react';
import { formatHz, parseHz, type Config, type ConfigResponse } from './api';
import { Field, NumberInput, RestartBadge, Toggle } from './fields';
import { RECORD_FORMATS, type RecordFormat } from '../encoders';
import { MAP_STYLES, MAP_STYLE_NAMES } from '../map/styles';
import type { MapStyle } from '../protocol';
import { LANGS, type Lang, locale, useT } from '../i18n';

// Con el mapa (Leaflet), que se carga solo si hace falta.
const LocationPicker = lazy(() => import('./LocationPicker'));

const FFT_SIZES = [1024, 2048, 4096, 8192, 16384, 32768];

/** Lo que se reserva al prenderlo: unos dos minutos con un RTL-SDR a 2 MHz. */
const REWIND_MB = 512;

/** Cuánto tiempo entra en esa memoria, con el perfil más angosto y el más ancho. */
function rewindTimes(config: Config, text: (time: string, rate: string) => string) {
  const rates = config.receiver.flatMap((r) => r.profile.map((p) => parseHz(p.sample_rate) ?? 0)).filter(Boolean);
  const seconds = (rate: number) => (config.server.rewind_mb * 1e6) / (2 * rate);
  const show = (rate: number) => {
    const s = Math.round(seconds(rate));
    return text(s < 120 ? `${s} s` : `${Math.round(s / 60)} min`, formatHz(rate));
  };
  return [...new Set([Math.max(...rates), Math.min(...rates)])].filter(Number.isFinite).map(show).join(' · ');
}

export function GeneralSection({
  config,
  update,
  wsjt,
}: {
  config: Config;
  update: (fn: (c: Config) => void) => void;
  wsjt?: ConfigResponse['wsjt'];
}) {
  const t = useT();
  const g = t.general;
  const s = config.server;
  const d = config.decoders;
  /** Se está por elegir un punto, o ya hay uno. */
  const [placing, setPlacing] = useState(!!s.location);
  return (
    <>
      <section className="card">
        <h2>{g.receiver}</h2>
        <Field label={g.name} hint={g.nameHint}>
          <input value={s.name} onChange={(e) => update((c) => void (c.server.name = e.target.value))} />
        </Field>
        <div className="row">
          <Field label={g.callsign} hint={g.callsignHint}>
            <input
              value={s.callsign ?? ''}
              maxLength={40}
              onChange={(e) => update((c) => void (c.server.callsign = e.target.value))}
            />
          </Field>
          <Field label={g.nickname} hint={g.nicknameHint}>
            <input
              value={s.nickname ?? ''}
              maxLength={60}
              onChange={(e) => update((c) => void (c.server.nickname = e.target.value))}
            />
          </Field>
        </div>
        <Field label={g.language} hint={g.languageHint}>
          <select
            value={s.language ?? ''}
            onChange={(e) => update((c) => void (c.server.language = (e.target.value || null) as Lang | null))}
          >
            <option value="">{g.languageAuto}</option>
            {LANGS.map((l) => (
              <option key={l.id} value={l.id}>
                {l.name}
              </option>
            ))}
          </select>
        </Field>
        <Toggle
          label={g.publishLocation}
          checked={placing}
          onChange={(v) => {
            setPlacing(v);
            if (!v) update((c) => void (c.server.location = null));
          }}
          hint={g.publishLocationHint}
        />
        {placing && (
          <Suspense fallback={null}>
            <LocationPicker
              value={s.location}
              geocoder={s.geocoder}
              onChange={(fn) => update((c) => void (c.server.location = fn(c.server.location)))}
            />
          </Suspense>
        )}
      </section>

      <section className="card">
        <h2>{g.waterfall}</h2>
        <div className="row">
          <Field label={g.fftSize} hint={g.fftSizeHint}>
            <select
              value={s.fft_size}
              onChange={(e) => update((c) => void (c.server.fft_size = Number(e.target.value)))}
            >
              {FFT_SIZES.map((n) => (
                <option key={n} value={n}>
                  {n.toLocaleString(locale())}
                </option>
              ))}
            </select>
          </Field>
          <Field label={g.fps} hint={g.fpsHint}>
            <NumberInput
              value={s.fft_fps}
              min={1}
              max={60}
              onChange={(v) => update((c) => void (c.server.fft_fps = v))}
            />
          </Field>
        </div>
      </section>

      <section className="card">
        <h2>{g.audio}</h2>
        <div className="row">
          <Field label={g.codec} hint={g.codecHints[s.audio_codec]}>
            <select
              value={s.audio_codec}
              onChange={(e) => update((c) => void (c.server.audio_codec = e.target.value as typeof s.audio_codec))}
            >
              <option value="adpcm">ADPCM</option>
              <option value="opus">Opus</option>
            </select>
          </Field>
          {s.audio_codec === 'opus' && (
            <Field label={g.quality} hint={g.qualityHints[s.audio_quality]}>
              <select
                value={s.audio_quality}
                onChange={(e) => update((c) => void (c.server.audio_quality = e.target.value as typeof s.audio_quality))}
              >
                {(['low', 'normal', 'high'] as const).map((q) => (
                  <option key={q} value={q}>
                    {g.qualities[q]}
                  </option>
                ))}
              </select>
            </Field>
          )}
        </div>
      </section>

      <section className="card">
        <h2>{g.rewind}</h2>
        <Toggle
          label={g.rewindEnable}
          checked={s.rewind_mb > 0}
          onChange={(v) => update((c) => void (c.server.rewind_mb = v ? REWIND_MB : 0))}
          hint={g.rewindHint}
        />
        {s.rewind_mb > 0 && (
          <Field label={g.rewindMb} hint={rewindTimes(config, g.rewindTime)}>
            <NumberInput
              value={s.rewind_mb}
              min={1}
              max={65536}
              onChange={(v) => update((c) => void (c.server.rewind_mb = Number.isNaN(v) ? REWIND_MB : Math.max(1, Math.round(v))))}
            />
          </Field>
        )}
      </section>

      <section className="card">
        <h2>{g.recording}</h2>
        <Field label={g.recordFormat} hint={g.recordHints[s.record_format]}>
          <select
            value={s.record_format}
            onChange={(e) => update((c) => void (c.server.record_format = e.target.value as RecordFormat))}
          >
            {RECORD_FORMATS.map((f) => (
              <option key={f} value={f}>
                {g.recordFormats[f]}
              </option>
            ))}
          </select>
        </Field>
        <p className="hint">{g.recordingHint}</p>
      </section>

      <section className="card">
        <h2>{g.digital}</h2>
        <p className="hint">
          {g.wsjtIntro1}{' '}
          <a href="https://wsjt.sourceforge.io/wsjtx.html" target="_blank" rel="noreferrer">
            WSJT-X
          </a>{' '}
          (<code>jt9</code> {g.and} <code>wsprd</code>). {g.wsjtIntro2}
        </p>
        <div className="wsjt-status">
          <span className={wsjt?.jt9 ? 'ok' : 'bad'}>{wsjt?.jt9 ? `✓ jt9: ${wsjt.jt9}` : `✗ ${g.jt9Missing}`}</span>
          <span className={wsjt?.wsprd ? 'ok' : 'bad'}>
            {wsjt?.wsprd ? `✓ wsprd: ${wsjt.wsprd}` : `✗ ${g.wsprdMissing}`}
          </span>
        </div>
        <Field
          label={g.wsjtPath}
          hint={
            <>
              {g.wsjtPathHint1} <code>C:\WSJT\wsjtx</code> {g.or} <code>/opt/wsjtx</code>. {g.wsjtPathHint2}
            </>
          }
        >
          <input
            value={d.wsjt_path ?? ''}
            placeholder={g.automatic}
            onChange={(e) => update((c) => void (c.decoders.wsjt_path = e.target.value.trim() || null))}
          />
        </Field>
        <p>
          {g.sensorsIntro1}{' '}
          <a href="https://github.com/merbanan/rtl_433/releases" target="_blank" rel="noreferrer">
            rtl_433
          </a>
          . {g.sensorsIntro2}
        </p>
        <div className="wsjt-status">
          <span className={wsjt?.rtl_433 ? 'ok' : 'bad'}>
            {wsjt?.rtl_433 ? `✓ rtl_433: ${wsjt.rtl_433}` : `✗ ${g.rtl433Missing}`}
          </span>
        </div>
        <Field
          label={g.rtl433Path}
          hint={
            <>
              {g.wsjtPathHint1} <code>C:\rtl_433</code>. {g.wsjtPathHint2}
            </>
          }
        >
          <input
            value={d.rtl_433_path ?? ''}
            placeholder={g.automatic}
            onChange={(e) => update((c) => void (c.decoders.rtl_433_path = e.target.value.trim() || null))}
          />
        </Field>
        <Field
          label={g.codecserver}
          hint={
            <>
              {g.codecserverHint1}{' '}
              <a href="https://github.com/jketterl/codecserver" target="_blank" rel="noreferrer">
                codecserver
              </a>{' '}
              {g.codecserverHint2} <code>192.168.1.20:1073</code>. {g.codecserverHint3}
            </>
          }
        >
          <input
            value={d.codecserver ?? ''}
            placeholder="localhost:1073"
            onChange={(e) => update((c) => void (c.decoders.codecserver = e.target.value.trim() || null))}
          />
        </Field>
        <div className="row">
          <Field label={g.depth} hint={g.depthHint}>
            <select
              value={d.decoding_depth}
              onChange={(e) => update((c) => void (c.decoders.decoding_depth = Number(e.target.value)))}
            >
              <option value={1}>1 · {g.depthFast}</option>
              <option value={2}>2 · {g.depthNormal}</option>
              <option value={3}>3 · {g.depthDeep}</option>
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
          <Field label={g.mapStyle} hint={g.mapStyleHint}>
            <select
              value={d.map_style}
              onChange={(e) => update((c) => void (c.decoders.map_style = e.target.value as MapStyle))}
            >
              {MAP_STYLE_NAMES.map((s) => (
                <option key={s} value={s}>
                  {MAP_STYLES[s].label}
                </option>
              ))}
            </select>
          </Field>
        </div>
        <Field
          label={g.stadiaKey}
          hint={
            <>
              {g.stadiaKeyHint}{' '}
              <a href="https://client.stadiamaps.com/" target="_blank" rel="noreferrer">
                stadiamaps.com
              </a>
            </>
          }
        >
          <input
            value={d.stadia_key ?? ''}
            placeholder={t.reports.optional}
            onChange={(e) => update((c) => void (c.decoders.stadia_key = e.target.value.trim()))}
          />
        </Field>
      </section>

      <StatisticsCard config={config} update={update} />

      <section className="card">
        <h2>{g.rig}</h2>
        <Toggle
          label={g.rigEnable}
          checked={config.rig.enabled}
          onChange={(v) => update((c) => void (c.rig.enabled = v))}
          hint={g.rigHint}
        />
        {config.rig.enabled && (
          <Field
            label={g.rigServer}
            hint={
              <>
                {g.rigServerHint} <code>rigctld -m 3073 -r COM5</code>
              </>
            }
          >
            <input
              value={config.rig.server}
              placeholder="localhost:4532"
              onChange={(e) => update((c) => void (c.rig.server = e.target.value.trim()))}
            />
          </Field>
        )}
      </section>

      <section className="card">
        <h2>{g.network}</h2>
        <div className="row">
          <Field
            label={g.bind}
            hint={
              <>
                <code>0.0.0.0</code> = {g.bindAll}; <code>127.0.0.1</code> = {g.bindLocal}. <RestartBadge />
              </>
            }
          >
            <input value={s.bind} onChange={(e) => update((c) => void (c.server.bind = e.target.value.trim()))} />
          </Field>
          <Field label={g.port} hint={<RestartBadge />}>
            <NumberInput value={s.port} min={1} max={65535} onChange={(v) => update((c) => void (c.server.port = v))} />
          </Field>
        </div>
        <Toggle
          label={g.legacy}
          checked={s.legacy_protocol}
          onChange={(v) => update((c) => void (c.server.legacy_protocol = v))}
          hint={
            <>
              {g.legacyHint} <code>/ws/</code>. <RestartBadge />
            </>
          }
        />
      </section>
    </>
  );
}
