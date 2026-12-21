import { useApp } from '../store';
import { useT } from '../i18n';

// Escala aproximada para receptores de 8 bits: S9 ≈ −40 dBFS, 6 dB por unidad S.
const S9 = -40;

function sUnits(db: number): string {
  if (db >= S9) return `S9+${Math.round(db - S9)}`;
  const s = Math.max(0, 9 + Math.floor((db - S9) / 6));
  return `S${s}`;
}

export function SMeter() {
  const db = useApp((s) => s.smeterDb);
  const audioOn = useApp((s) => s.audioOn);
  const t = useT();
  const pct = db === null ? 0 : Math.max(0, Math.min(100, ((db + 110) / 100) * 100));
  return (
    <div className="smeter" title={t.smeter.title} aria-label="S-meter">
      <div className="smeter-bar">
        <div className="smeter-fill" style={{ width: `${pct}%` }} />
      </div>
      <span className="smeter-text">
        {db === null ? (audioOn ? '…' : 'S-meter') : `${sUnits(db)} · ${db.toFixed(0)} dBFS`}
      </span>
    </div>
  );
}
