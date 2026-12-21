import { useApp } from '../store';
import { useT } from '../i18n';

/** Nombre, texto y tipo de programa de la FM comercial que se escucha (RDS). */
export function RdsInfo() {
  const rds = useApp((s) => s.rds);
  const wfm = useApp((s) => s.mode === 'wfm');
  const t = useT();
  if (!rds || !wfm) return null;
  const program = t.rds.programs[rds.program];
  return (
    <div className="rds" role="group" aria-label={t.rds.label}>
      <span className="rds-head">
        <strong>{rds.name ?? `RDS ${rds.pi}`}</strong>
        {program && <small>{program}</small>}
        {rds.traffic && (
          <small className={rds.announcement ? 'on' : ''}>{rds.announcement ? t.rds.trafficNow : t.rds.traffic}</small>
        )}
      </span>
      {rds.text && <span className="rds-text">{rds.text}</span>}
    </div>
  );
}
