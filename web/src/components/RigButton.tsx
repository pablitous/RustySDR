import { useEffect } from 'react';
import { useT } from '../i18n';
import { findRig, setRig, useRig } from '../rig';
import { useApp } from '../store';
import { Icon } from './Icon';

/** Prende y apaga la sintonía a la par con el equipo de radio. */
export function RigButton() {
  const user = useApp((s) => s.user);
  const { available, on, error } = useRig();
  const t = useT();
  useEffect(() => void findRig(user), [user]);
  if (!available) return null;
  return (
    <button
      className={`chip ${on ? 'active' : ''}`}
      aria-pressed={on}
      aria-label={t.rig.label}
      title={on && error ? error : on ? t.rig.on : t.rig.off}
      onClick={() => setRig(!on)}
    >
      TRX{on && error && <Icon name="warning" size={14} />}
    </button>
  );
}
