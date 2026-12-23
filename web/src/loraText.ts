// Lo que dice una trama de LoRa, en el idioma elegido. Lo usan el panel y el mapa.
import type { Dict } from './i18n';
import type { LoraInfo } from './protocol';
import { num } from './sondeText';

export const LORA_NETS: Record<LoraInfo['net'], string> = {
  aprs: 'APRS',
  meshtastic: 'Meshtastic',
  meshcore: 'MeshCore',
  meshcom: 'MeshCom',
  lorawan: 'LoRaWAN',
  fanet: 'FANET',
};

/** Nombre de quien transmite, o su número. */
export const loraName = (l: LoraInfo, t: Dict) => l.name ?? l.id ?? t.lora.unknown;

/** Qué clase de estación es. */
export const loraRole = (l: LoraInfo, t: Dict): string | null =>
  l.role ? ((t.lora.roles as Record<string, string>)[l.role] ?? null) : null;

/** Todo lo que trae, menos el texto. */
export function loraDetail(l: LoraInfo, t: Dict): string {
  const climb = l.climb_ms ?? 0;
  const moving = (l.speed_kmh ?? 0) >= 1;
  return [
    loraRole(l, t),
    l.altitude_m != null && `${num(l.altitude_m)} m`,
    Math.abs(climb) >= 0.1 && `${climb > 0 ? '↑' : '↓'} ${num(Math.abs(climb), 1)} m/s`,
    moving && `${num(l.speed_kmh!)} km/h`,
    moving && l.course != null && t.ais.course(Math.round(l.course)),
    l.temperature_c != null && `${num(l.temperature_c, 1)} °C`,
    l.humidity != null && t.aprs.humidity(Math.round(l.humidity)),
    l.pressure_hpa != null && `${num(l.pressure_hpa, 1)} hPa`,
    l.wind_kmh != null && t.aprs.wind(`${num(l.wind_kmh)} km/h${l.wind_dir != null ? ` ${Math.round(l.wind_dir)}°` : ''}`),
    l.gust_kmh != null && t.aprs.gusts(Math.round(l.gust_kmh)),
    l.battery != null && t.lora.battery(num(l.battery)),
    l.voltage != null && `${num(l.voltage, 2)} V`,
    l.counter != null && t.lora.counter(l.counter),
    l.port != null && t.lora.port(l.port),
    l.size != null && t.lora.bytes(l.size),
  ]
    .filter(Boolean)
    .join(' · ');
}
