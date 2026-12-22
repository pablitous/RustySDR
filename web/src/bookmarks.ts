// Bookmarks personales: se guardan en el servidor, por usuario.
import { connection } from './connection';
import { t } from './i18n';
import type { Bookmark, BookmarksResponse } from './protocol';
import { call } from './settings/api';
import { useApp } from './store';

const PATH = '/api/v2/bookmarks';

const apply = ({ user, marks }: BookmarksResponse) => useApp.getState().set({ user, bookmarks: marks });

export async function loadBookmarks() {
  try {
    apply(await call<BookmarksResponse>('GET', PATH));
  } catch {
    // Sin bookmarks se puede escuchar igual.
  }
}

export const saveBookmark = async (b: Omit<Bookmark, 'mine'>) => apply(await call<BookmarksResponse>('POST', PATH, b));
export const deleteBookmark = async (id: number) => apply(await call<BookmarksResponse>('DELETE', `${PATH}/${id}`));

/** Sintoniza un bookmark; si queda fuera de la banda visible, pasa a un perfil que lo incluya.
 *  Devuelve si se pudo. */
export function goTo(b: Pick<Bookmark, 'freq_hz' | 'mode'>): boolean {
  const { rx, receivers, set } = useApp.getState();
  if (!rx) return false;
  set({ error: null });
  // Bien en el borde la señal llega mal: se deja un margen.
  const fits = (center: number, rate: number) => Math.abs(b.freq_hz - center) <= rate * 0.47;
  if (fits(rx.center_hz, rx.sample_rate)) {
    connection.tune(b.freq_hz - rx.center_hz, b.mode);
    return true;
  }
  const options = receivers
    .flatMap((r) => r.profiles.map((p, profile) => ({ receiver: r.id, profile, p })))
    .filter(({ p }) => fits(p.center_hz, p.sample_rate))
    // Mejor en el receptor que se está usando, y lo más al centro posible.
    .sort(
      (a, c) =>
        Number(c.receiver === rx.receiver) - Number(a.receiver === rx.receiver) ||
        Math.abs(a.p.center_hz - b.freq_hz) - Math.abs(c.p.center_hz - b.freq_hz),
    );
  if (options.length === 0) {
    set({ error: t().bookmarks.noProfile(b.freq_hz / 1e6) });
    return false;
  }
  connection.tuneInProfile(options[0].receiver, options[0].profile, b.freq_hz, b.mode);
  return true;
}
