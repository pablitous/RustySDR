import { ask } from '../ask';
import { useRef, useState } from 'react';
import { api } from './api';
import { useT } from '../i18n';

/** Descargar y restaurar una copia de seguridad completa (configuración, usuarios y último estado). */
export function BackupSection({ path, onError }: { path: string; onError: (e: unknown) => void }) {
  const file = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const t = useT();
  const b = t.backup;
  const folder = path.replace(/[\\/][^\\/]*$/, '') || '.';

  const restore = async (f: File) => {
    let data: unknown;
    try {
      data = JSON.parse(await f.text());
    } catch {
      onError(new Error(b.notJson));
      return;
    }
    if (!(await ask(b.confirmRestore))) return;
    setBusy(true);
    try {
      const r = await api.restore(data);
      setMsg(b.restored(r.restart_required));
      setTimeout(() => location.reload(), 2500);
    } catch (e) {
      onError(e);
    } finally {
      setBusy(false);
      if (file.current) file.current.value = '';
    }
  };

  return (
    <>
      <section className="card">
        <h2>{b.where}</h2>
        <p className="hint">
          {b.folder1} <code>{folder}</code>. {b.folder2}
        </p>
        <ul className="file-list">
          <li>
            <code>config.toml</code> — {b.configToml}
          </li>
          <li>
            <code>users.json</code> — {b.usersJson}
          </li>
          <li>
            <code>state.json</code> — {b.stateJson}
          </li>
          <li>
            <code>bookmarks.json</code> — {b.bookmarksJson}
          </li>
          <li>
            <code>bans.json</code> — {b.bansJson}
          </li>
          <li>
            <code>spots.jsonl</code>, <code>images/</code>, <code>eibi.csv</code>, <code>selcal-base.csv</code> — {b.received}
          </li>
          <li>
            <code>selcal.csv</code> — {b.selcalCsv}
          </li>
          <li>
            <code>plugins/</code> — {b.pluginsDir}
          </li>
          <li>
            <code>sessions.json</code> — {b.sessionsJson}
          </li>
          <li>
            <code>backups/</code> — {b.backupsDir}
          </li>
        </ul>
      </section>

      <section className="card">
        <h2>{b.fileTitle}</h2>
        <p className="hint">{b.fileHint}</p>
        <div className="row">
          <a className="play as-button" href="/api/v2/admin/backup" download>
            {b.download}
          </a>
          <button className="chip" disabled={busy} onClick={() => file.current?.click()}>
            {busy ? b.restoring : b.restore}
          </button>
          <input
            ref={file}
            type="file"
            accept="application/json,.json"
            hidden
            onChange={(e) => {
              const f = e.target.files?.[0];
              if (f) void restore(f);
            }}
          />
        </div>
        {msg && <p className="ok">{msg}</p>}
      </section>
    </>
  );
}
