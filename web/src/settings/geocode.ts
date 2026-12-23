// Direcciones, ciudades y altura para configurar la ubicación. Consulta servicios públicos desde el navegador
// de quien configura, y solo cuando lo pide: el de OpenStreetMap acepta una consulta por segundo y no deja
// buscar mientras se escribe.
import { currentLang } from '../i18n';

export interface Found {
  lat: number;
  lon: number;
  /** La dirección completa, para elegir entre varias. */
  name: string;
  /** Ciudad, provincia y país. */
  place: string;
}

interface Answer {
  lat: string;
  lon: string;
  display_name: string;
  address?: Record<string, string>;
}

const cache = new Map<string, unknown>();
let next = 0;

/** Como `AbortSignal.timeout`, que Safari no tiene hasta la 16. */
function timeout(ms: number): AbortSignal {
  const c = new AbortController();
  setTimeout(() => c.abort(), ms);
  return c.signal;
}

async function ask<T>(url: string): Promise<T> {
  if (cache.has(url)) return cache.get(url) as T;
  const wait = next - Date.now();
  next = Math.max(next, Date.now()) + 1100;
  if (wait > 0) await new Promise((done) => setTimeout(done, wait));
  const r = await fetch(url, { signal: timeout(15_000) });
  if (!r.ok) throw new Error(`${r.status}`);
  const data = (await r.json()) as T;
  cache.set(url, data);
  return data;
}

function placeOf(a: Record<string, string> = {}): string {
  const city = a.city ?? a.town ?? a.village ?? a.municipality ?? a.hamlet ?? a.county ?? a.state_district;
  return [city, a.state ?? a.province ?? a.region, a.country].filter(Boolean).join(', ');
}

const query = (server: string, path: string, q: Record<string, string>) =>
  `${server.replace(/\/+$/, '')}/${path}?${new URLSearchParams({
    format: 'jsonv2',
    addressdetails: '1',
    'accept-language': currentLang(),
    ...q,
  })}`;

export async function findAddress(server: string, text: string): Promise<Found[]> {
  const list = await ask<Answer[]>(query(server, 'search', { q: text, limit: '5' }));
  return list.map((a) => ({ lat: Number(a.lat), lon: Number(a.lon), name: a.display_name, place: placeOf(a.address) }));
}

/** La ciudad de un punto; vacía si no hay (en el mar). */
export async function placeAt(server: string, lat: number, lon: number): Promise<string> {
  const a = await ask<Partial<Answer>>(query(server, 'reverse', { lat: String(lat), lon: String(lon), zoom: '12' }));
  return placeOf(a.address);
}

/** Metros sobre el nivel del mar del terreno. */
export async function altitudeAt(lat: number, lon: number): Promise<number | null> {
  const r = await fetch(`https://api.open-meteo.com/v1/elevation?latitude=${lat}&longitude=${lon}`, {
    signal: timeout(15_000),
  });
  if (!r.ok) throw new Error(`${r.status}`);
  const m = ((await r.json()) as { elevation?: number[] }).elevation?.[0];
  return typeof m === 'number' && Number.isFinite(m) ? Math.round(m) : null;
}
