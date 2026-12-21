import { connection } from '../connection';
import { audioPlayer } from '../audio';
import { autoStep, useApp } from '../store';
import { MODE_LABELS, STEPS, isDigital } from '../tuning';
import { formatShort } from '../format';
import { useT } from '../i18n';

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
  const smeterDb = useApp((s) => s.smeterDb);
  const status = useApp((s) => s.status);
  const set = useApp((s) => s.set);
  const stepOverride = useApp((s) => s.stepOverride);
  const auto = useApp(autoStep);
  const setStep = (v: number | null) => {
    if (v) localStorage.setItem('rustysdr.step', String(v));
    else localStorage.removeItem('rustysdr.step');
    set({ stepOverride: v });
  };

  const width = highCut - lowCut;
  const digital = isDigital(mode);
  const changeWidth = (factor: number) => {
    const center = (lowCut + highCut) / 2;
    const half = Math.max(50, (width * factor) / 2);
    connection.tune(tunedOffset, mode, Math.round(center - half), Math.round(center + half));
  };

  return (
    <section className="controls" aria-label={t.controls.label}>
      <button
        className={`play ${audioOn ? 'on' : ''}`}
        onClick={() => void connection.setAudio(!audioOn)}
        disabled={status !== 'open'}
        aria-pressed={audioOn}
      >
        {audioOn ? `■ ${t.controls.stop}` : `▶ ${t.controls.listen}`}
      </button>

      {(['analog', 'digital'] as const).map((kind) => (
        <div
          key={kind}
          className={`group modes-${kind}`}
          role="radiogroup"
          aria-label={kind === 'analog' ? t.controls.mode : t.controls.digitalModes}
        >
          {kind === 'digital' && modes.some((m) => m.kind === 'digital') && <span>{t.controls.digital}</span>}
          {modes
            .filter((m) => (m.kind ?? 'analog') === kind)
            .map((m) => (
              <button
                key={m.name}
                role="radio"
                aria-checked={m.name === mode}
                className={`chip ${m.name === mode ? 'active' : ''}`}
                title={
                  m.kind === 'digital'
                    ? t.controls.decodesOver(MODE_LABELS[m.name], m.underlying?.toUpperCase() ?? '')
                    : undefined
                }
                onClick={() => connection.tune(tunedOffset, m.name)}
              >
                {MODE_LABELS[m.name]}
              </button>
            ))}
        </div>
      ))}

      <div className="group" aria-label={t.controls.filterWidth}>
        <button className="chip" onClick={() => changeWidth(0.8)} title={t.controls.narrower}>
          −
        </button>
        <span className="value" title={t.controls.filterRange(lowCut, highCut)}>
          {t.controls.filter} {formatShort(width)}
        </span>
        <button className="chip" onClick={() => changeWidth(1.25)} title={t.controls.wider}>
          +
        </button>
      </div>

      <label className="group" title={t.controls.stepTitle}>
        <span>{t.controls.step}</span>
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

      <label
        className={`group slider ${digital ? 'disabled' : ''}`}
        title={digital ? t.controls.squelchDigital : t.controls.squelchTitle}
      >
        <span>Squelch</span>
        <input
          type="range"
          min={-120}
          max={-10}
          step={1}
          disabled={digital}
          value={squelchDb ?? -120}
          onChange={(e) => {
            const v = Number(e.target.value);
            connection.setSquelch(v <= -120 ? null : v);
          }}
        />
        <span className="value">{squelchDb === null ? t.controls.squelchOpen : `${squelchDb} dB`}</span>
        <button
          className="chip"
          disabled={smeterDb === null || digital}
          title={t.controls.squelchAuto}
          onClick={() => smeterDb !== null && connection.setSquelch(Math.round(smeterDb + 6))}
        >
          {t.common.auto}
        </button>
      </label>

      <div className="group slider">
        <button
          className={`chip mute ${muted ? 'active' : ''}`}
          aria-pressed={muted}
          title={muted ? t.controls.unmute : t.controls.mute}
          onClick={() => {
            set({ muted: !muted });
            audioPlayer.setVolume(muted ? volume : 0);
          }}
        >
          {muted ? `🔇 ${t.controls.muted}` : '🔊'}
        </button>
        <span>{t.controls.volume}</span>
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
    </section>
  );
}
