import { useState } from 'react';
import { useT } from '../i18n';
import { api } from '../settings/api';

/** Pide la contraseña para escuchar, si el receptor es privado. */
export function ListenLock({ onDone }: { onDone: () => void }) {
  const t = useT();
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <form
      className="goodbye"
      onSubmit={(e) => {
        e.preventDefault();
        setBusy(true);
        api
          .listen(password)
          .then(onDone)
          .catch((err: Error) => setError(err.message))
          .finally(() => setBusy(false));
      }}
    >
      <label className="field">
        <span>{t.access.locked}</span>
        <input
          type="password"
          autoFocus
          required
          value={password}
          autoComplete="current-password"
          aria-label={t.access.password}
          onChange={(e) => setPassword(e.target.value)}
        />
      </label>
      {error && (
        <p className="err" role="alert">
          {error}
        </p>
      )}
      <button className="play" disabled={busy}>
        <span>{t.access.enter}</span>
      </button>
      <SignInLink />
    </form>
  );
}

/** Quien tiene usuario entra igual, después de iniciar sesión. */
export function SignInLink() {
  const t = useT();
  return <a href="/settings">{t.access.signIn}</a>;
}
