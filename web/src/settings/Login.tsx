import { useState } from 'react';
import { api, type Me } from './api';
import { useT } from '../i18n';

/** Inicio de sesión, o creación del primer usuario si todavía no hay ninguno. */
export function Login({ me, onDone }: { me: Me; onDone: () => void }) {
  const [user, setUser] = useState(me.setup_required ? 'admin' : '');
  const [password, setPassword] = useState('');
  const [repeat, setRepeat] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const t = useT();
  const l = t.login;

  if (me.setup_required && !me.setup_allowed) {
    return (
      <div className="card login">
        <h2>{l.noAdmin}</h2>
        <p>{l.noAdminWhy}</p>
        <ul>
          <li>
            {l.opening} <code>http://127.0.0.1:{location.port || '80'}/settings</code> {l.onThatComputer}
          </li>
          <li>
            {l.withCommand} <code>rustysdr user add admin</code> ({l.inDocker}{' '}
            <code>docker compose exec rustysdr rustysdr user add admin</code>).
          </li>
        </ul>
      </div>
    );
  }

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);
    if (me.setup_required && password !== repeat) {
      setError(l.mismatch);
      return;
    }
    setBusy(true);
    try {
      if (me.setup_required) await api.setup(user.trim(), password);
      else await api.login(user.trim(), password);
      onDone();
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <form className="card login" onSubmit={(e) => void submit(e)}>
      <h2>{me.setup_required ? l.createAdmin : l.signIn}</h2>
      {me.setup_required && <p className="hint">{l.firstTime}</p>}
      <label className="field">
        <span>{l.user}</span>
        <input value={user} onChange={(e) => setUser(e.target.value)} autoComplete="username" autoFocus required />
      </label>
      <label className="field">
        <span>{l.password}</span>
        <input
          type="password"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          autoComplete={me.setup_required ? 'new-password' : 'current-password'}
          minLength={me.setup_required ? 8 : undefined}
          required
        />
      </label>
      {me.setup_required && (
        <label className="field">
          <span>{l.repeat}</span>
          <input
            type="password"
            value={repeat}
            onChange={(e) => setRepeat(e.target.value)}
            autoComplete="new-password"
            required
          />
        </label>
      )}
      {error && <p className="err">{error}</p>}
      <button className="play" disabled={busy}>
        {busy ? l.wait : me.setup_required ? l.createAndEnter : l.enter}
      </button>
    </form>
  );
}
