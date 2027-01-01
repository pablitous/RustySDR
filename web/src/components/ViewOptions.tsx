import { useT } from '../i18n';
import { useBroadcasts } from '../broadcasts';
import { setDataSaver, setVisible, useApp } from '../store';
import { Icon } from './Icon';

/** Contraste automático y qué partes se muestran. En el celular van en el menú. */
export function ViewOptions() {
  const wfAuto = useApp((s) => s.wfAuto);
  const showSpectrum = useApp((s) => s.showSpectrum);
  const showBands = useApp((s) => s.showBands);
  const showMarks = useApp((s) => s.showMarks);
  const showStations = useApp((s) => s.showStations);
  const showOthers = useApp((s) => s.showOthers);
  const sharesTuning = useApp((s) => s.others !== null);
  const problem = useBroadcasts((s) => s.error);
  const dataSaver = useApp((s) => s.dataSaver);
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
      <label className="check" title={(showStations && problem) || t.stations.title}>
        <input type="checkbox" checked={showStations} onChange={(e) => setVisible({ showStations: e.target.checked })} />
        {t.stations.label}
        {showStations && problem && <span className="bad"><Icon name="warning" size={14} /></span>}
      </label>
      {sharesTuning && (
        <label className="check" title={t.others.title}>
          <input type="checkbox" checked={showOthers} onChange={(e) => setVisible({ showOthers: e.target.checked })} />
          {t.others.label}
        </label>
      )}
      <label className="check saver" title={t.waterfall.saverTitle}>
        <input type="checkbox" checked={dataSaver} onChange={(e) => setDataSaver(e.target.checked)} />
        {t.waterfall.saver}
      </label>
    </div>
  );
}
