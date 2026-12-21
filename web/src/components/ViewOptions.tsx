import { useT } from '../i18n';
import { setVisible, useApp } from '../store';

/** Contraste automático y qué partes se muestran. En el celular van en el menú. */
export function ViewOptions() {
  const wfAuto = useApp((s) => s.wfAuto);
  const showSpectrum = useApp((s) => s.showSpectrum);
  const showBands = useApp((s) => s.showBands);
  const showMarks = useApp((s) => s.showMarks);
  const set = useApp((s) => s.set);
  const t = useT();
  return (
    <div className="view-options">
      <button
        className={`chip ${wfAuto ? 'active' : ''}`}
        aria-pressed={wfAuto}
        onClick={() => set({ wfAuto: !wfAuto })}
        title={t.waterfall.autoTitle}
      >
        {t.waterfall.auto}
      </button>
      <label className="check" title={t.ruler.spectrumTitle}>
        <input type="checkbox" checked={showSpectrum} onChange={(e) => setVisible({ showSpectrum: e.target.checked })} />
        {t.ruler.spectrum}
      </label>
      <label className="check" title={t.ruler.bandsTitle}>
        <input type="checkbox" checked={showBands} onChange={(e) => setVisible({ showBands: e.target.checked })} />
        {t.ruler.bands}
      </label>
      <label className="check" title={t.ruler.marksTitle}>
        <input type="checkbox" checked={showMarks} onChange={(e) => setVisible({ showMarks: e.target.checked })} />
        {t.ruler.marks}
      </label>
    </div>
  );
}
