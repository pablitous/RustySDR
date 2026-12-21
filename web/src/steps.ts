import { connection } from './connection';
import { currentStep, useApp } from './store';
import { snapOffset } from './tuning';

/** Mueve la frecuencia sintonizada `steps` pasos, sin salir de la banda. */
export function tuneSteps(steps: number) {
  const s = useApp.getState();
  if (!s.rx) return;
  const step = currentStep(s) * Math.abs(steps);
  const next = snapOffset(s.rx.center_hz, s.tunedOffset + step * Math.sign(steps), step);
  if (Math.abs(next) <= s.rx.sample_rate / 2) connection.tune(next);
}
