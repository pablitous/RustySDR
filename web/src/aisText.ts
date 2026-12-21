// Textos de AIS en el idioma de la interfaz: el servidor manda códigos (tipo de emisor, tipo de
// barco, estado de navegación, tipo de mensaje).
import type { Dict } from './i18n';
import type { AisKind } from './protocol';

export const aisKind = (k: AisKind | undefined, t: Dict) => t.ais.kinds[k ?? 'unknown'] ?? t.ais.kinds.unknown;

export function aisShipType(code: number | null | undefined, t: Dict): string | null {
  if (code == null) return null;
  const s = t.ais.shipTypes;
  if (code >= 20 && code <= 29) return s.wig;
  if (code >= 40 && code <= 49) return s.hsc;
  if (code >= 60 && code <= 69) return s.passenger;
  if (code >= 70 && code <= 79) return s.cargo;
  if (code >= 80 && code <= 89) return s.tanker;
  if (code >= 90 && code <= 99) return s.other;
  return s.byCode[code] ?? null;
}

export const aisStatus = (code: number | null | undefined, t: Dict): string | null =>
  code == null ? null : (t.ais.statuses[code] ?? null);

export const aisMsgType = (n: number, t: Dict): string => t.ais.msgTypes[n] ?? t.ais.msgTypes[0];
