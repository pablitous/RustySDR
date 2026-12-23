import { useState } from 'react';
import { connection } from '../connection';
import { audioPlayer } from '../audio';
import { autoStep, useApp, type Level } from '../store';
import { RigButton } from './RigButton';
import { RewindButton } from './Rewind';
import { ScanRecord } from './ScanRecord';
import { TuneButtons } from './TuneButtons';
import { MODE_LABELS, STEPS, isDigital, scaleFilter } from '../tuning';
import { formatShort } from '../format';
import { useT } from '../i18n';
import type { ModeInfo, ModeName } from '../protocol';
import { Icon } from './Icon';

/** Modos con botón propio; el resto se elige en la lista, que los tiene todos. */
const QUICK_MODES: ModeName[] = ['am', 'nfm', 'wfm', 'usb', 'lsb', 'cw'];

export function ControlPanel() {
  const t = useT();
  const modes = useApp((s) => s.modes);
  const mode = useApp((s) => s.mode);
  const tunedOffset = useApp((s) => s.tunedOffset);
  const lowCut = useApp((s) => s.lowCut);
  const highCut = useApp((s) => s.highCut);
  const squelchDb = useApp((s) => s.squelchDb);
  const audioOn = useApp((s) => s.audioOn);
  const volume = useApp((s) => s.volume);
  const muted = useApp((s) => s.muted);
  const squelchAuto = useApp((s) => s.squelchAuto);
  const nr = useApp((s) => s.nr);
  const nrAutoDb = useApp((s) => s.nrAutoDb);
  const nrDb = useApp((s) => s.nrDb);
  const status = useApp((s) => s.status);
  const set = useApp((s) => s.set);
  const stepOverride = useApp((s) => s.stepOverride);
  const auto = useApp(autoStep);
  const setStep = (v: number | null) => {
    if (v) localStorage.setItem('rustysdr.step', String(v));
    else localStorage.removeItem('rustysdr.step');
    set({ stepOverride: v });
  };

  /** En el celular, si se ven los controles que se usan menos. */
  const [more, setMore] = useState(false);
  const width = highCut - lowCut;
  const digital = isDigital(mode);
  const noNr = digital || mode === 'wfm';
  const changeWidth = (factor: number) => connection.setFilter(...scaleFilter(mode, lowCut, highCut, factor));

  const describe = (m: ModeInfo) =>
    m.kind === 'digital' ? t.controls.decodesOver(MODE_LABELS[m.name], m.underlying?.toUpperCase() ?? '') : undefined;

  return (
    <section className="controls" aria-label={t.controls.label}>
      <button
        className={`play ${audioOn ? 'on' : ''}`}
        onClick={() => void connection.setAudio(!audioOn)}
        disabled={status !== 'open'}
        aria-pressed={audioOn}
        aria-label={audioOn ? t.controls.stop : t.controls.listen}
      >
        <Icon name={audioOn ? 'stop' : 'play'} />
        <span> {audioOn ? t.controls.stop : t.controls.listen}</span>
      </button>

      <div className="group modes" role="radiogroup" aria-label={t.controls.mode}>
        {QUICK_MODES.map((name) => modes.find((m) => m.name === name))
          .filter((m) => m !== undefined)
          .map((m) => (
            <button
              key={m.name}
              role="radio"
              aria-checked={m.name === mode}
              className={`chip ${m.name === mode ? 'active' : ''}`}
              title={describe(m)}
              onClick={() => connection.tune(tunedOffset, m.name)}
            >
              {MODE_LABELS[m.name]}
            </button>
          ))}
        <select
          className={`chip ${QUICK_MODES.includes(mode) ? '' : 'active'}`}
          value={mode}
          aria-label={t.controls.allModes}
          title={t.controls.allModes}
          onChange={(e) => {
            connection.tune(tunedOffset, e.target.value as ModeName);
            // Sin el foco, las flechas vuelven a mover la frecuencia.
            e.target.blur();
          }}
        >
          {(['analog', 'digital'] as const).map((kind) => (
            <optgroup key={kind} label={t.controls[kind]}>
              {modes
                .filter((m) => (m.kind ?? 'analog') === kind)
                .map((m) => (
                  <option key={m.name} value={m.name} title={describe(m)}>
                    {MODE_LABELS[m.name]}
                  </option>
                ))}
            </optgroup>
          ))}
        </select>
      </div>

      <TuneButtons />
      <RewindButton />

      <button
        className={`chip more-button ${more ? 'active' : ''}`}
        aria-expanded={more}
        aria-label={t.controls.more}
        onClick={() => setMore(!more)}
      >
        <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden>
          <path d="M2 5h16M2 10h16M2 15h16" />
          <circle cx="13" cy="5" r="2.5" />
          <circle cx="6" cy="10" r="2.5" />
          <circle cx="12" cy="15" r="2.5" />
        </svg>
      </button>

      <div className={`more ${more ? 'open' : ''}`}>
        <div className="group" aria-label={t.controls.filterWidth}>
          <button className="chip" onClick={() => changeWidth(0.8)} title={t.controls.narrower}>
            −
          </button>
          <span className="value" title={t.controls.filterRange(lowCut, highCut)}>
            <span className="word">{t.controls.filter} </span>
            {formatShort(width)}
          </span>
          <button className="chip" onClick={() => changeWidth(1.25)} title={t.controls.wider}>
            +
          </button>
        </div>

        <label className="group" title={t.controls.stepTitle}>
          <span className="word">{t.controls.step}</span>
          <select
            className="chip"
            value={stepOverride ?? 0}
            onChange={(e) => setStep(Number(e.target.value) || null)}
            aria-label={t.controls.stepLabel}
          >
            <option value={0}>
              {t.common.auto} ({formatShort(auto)})
            </option>
            {STEPS.map((s) => (
              <option key={s} value={s}>
                {formatShort(s)}
              </option>
            ))}
          </select>
        </label>

        <LevelControl
          label="SQ"
          name={t.controls.squelch}
          title={digital ? t.controls.squelchDigital : t.controls.squelchTitle}
          disabled={digital}
          state={squelchAuto ? 'auto' : squelchDb === null ? 'off' : 'manual'}
          min={-120}
          max={-10}
          value={squelchDb}
          onNext={() => connection.nextSquelch()}
          onChange={(v) => connection.setSquelch(v)}
        />
        <LevelControl
          label="NR"
          name={t.controls.nr}
          title={noNr ? t.controls.nrUnused : t.controls.nrTitle}
          disabled={noNr}
          state={nr}
          min={0}
          max={30}
          value={nr === 'auto' ? nrAutoDb : nrDb}
          onNext={() => connection.setNoiseReduction(NEXT[nr])}
          onChange={(v) => connection.setNoiseReduction(v === null ? 'off' : 'manual', v ?? nrDb)}
        />

        <div className="group slider">
          <button
            className={`chip mute ${muted ? 'active' : ''}`}
            aria-pressed={muted}
            aria-label={muted ? t.controls.unmute : t.controls.mute}
            title={muted ? t.controls.unmute : t.controls.mute}
            onClick={() => {
              set({ muted: !muted });
              audioPlayer.setVolume(muted ? volume : 0);
            }}
          >
            <Icon name={muted ? 'muted' : 'sound'} size={20} />
          </button>
          <input
            type="range"
            min={0}
            max={1.5}
            step={0.01}
            value={volume}
            aria-label={t.controls.volume}
            onChange={(e) => {
              const v = Number(e.target.value);
              set({ volume: v, muted: false });
              audioPlayer.setVolume(v);
            }}
          />
        </div>

        <ScanRecord />
        <RigButton />
      </div>
    </section>
  );
}

const NEXT: Record<Level, Level> = { off: 'manual', manual: 'auto', auto: 'off' };

/** Un botón que pasa por apagado, manual y automático, con su barra. En el mínimo queda apagado, y moverla
 *  lo pone en manual. */
function LevelControl(p: {
  label: string;
  name: string;
  title: string;
  disabled: boolean;
  state: Level;
  min: number;
  max: number;
  value: number | null;
  onNext: () => void;
  /** `null` = al mínimo. */
  onChange: (value: number | null) => void;
}) {
  const t = useT();
  const state = p.disabled ? 'off' : p.state;
  const value = state === 'off' ? null : p.value;
  return (
    <div className={`group slider ${p.disabled ? 'disabled' : ''}`} title={p.title}>
      <button
        className={`chip level ${state}`}
        disabled={p.disabled}
        aria-label={`${p.name}: ${t.controls.level[state]}`}
        title={p.disabled ? undefined : `${p.name}: ${t.controls.level[state]}. ${t.controls.levelNext[state]}`}
        onClick={p.onNext}
      >
        {p.label}
      </button>
      <input
        type="range"
        min={p.min}
        max={p.max}
        step={1}
        disabled={p.disabled}
        // En automático, sin escuchar todavía no hay nivel: en el medio, para que no parezca apagado.
        value={value ?? (state === 'off' ? p.min : (p.min + p.max) / 2)}
        aria-label={p.title}
        onChange={(e) => {
          const v = Number(e.target.value);
          p.onChange(v <= p.min ? null : v);
        }}
      />
      <span className="value">
        {state === 'auto' && <span className="auto-word">{t.common.auto} </span>}
        {state === 'off' ? t.controls.level.off : value === null ? '—' : `${value} dB`}
      </span>
    </div>
  );
}
