import { ask } from '../ask';
import { useEffect, useState } from 'react';
import { api, type UserInfo } from './api';
import { Field } from './fields';
import { useT } from '../i18n';

export function UsersSection({ onError }: { onError: (e: unknown) => void }) {
  const [users, setUsers] = useState<UserInfo[]>([]);
  const [me, setMe] = useState<string | null>(null);
  const [name, setName] = useState('');
  const [pw, setPw] = useState('');
  const [cur, setCur] = useState('');
  const [next, setNext] = useState('');
  const [msg, setMsg] = useState<string | null>(null);
  const t = useT();
  const u_ = t.users;

  useEffect(() => {
    api.users().then(setUsers).catch(onError);
    api
      .me()
      .then((m) => setMe(m.user))
      .catch(onError);
  }, [onError]);

  return (
    <>
      <section className="card">
        <h2>{u_.title}</h2>
        <p className="hint">
          {u_.intro1} <code>users.json</code> {u_.intro2}
        </p>
        <ul className="user-list">
          {users.map((u) => (
            <li key={u.user}>
              <span>
                {u.user}
                {u.user === me && <em className="badge">{u_.you}</em>}
                {!u.enabled && <em className="badge">{u_.disabled}</em>}
              </span>
              <button
                className="chip danger"
                disabled={u.user === me || users.length === 1}
                onClick={async () => {
                  if (await ask(u_.confirmDelete(u.user))) api.removeUser(u.user).then(setUsers).catch(onError);
                }}
              >
                {u_.delete}
              </button>
            </li>
          ))}
        </ul>
        <form
          className="row"
          onSubmit={(e) => {
            e.preventDefault();
            api
              .addUser(name.trim(), pw)
              .then((u) => {
                setUsers(u);
                setName('');
                setPw('');
                setMsg(u_.created(name.trim()));
              })
              .catch(onError);
          }}
        >
          <Field label={u_.newUser}>
            <input value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" required />
          </Field>
          <Field label={t.login.password} hint={u_.minLength}>
            <input
              type="password"
              value={pw}
              onChange={(e) => setPw(e.target.value)}
              autoComplete="new-password"
              minLength={8}
              required
            />
          </Field>
          <button className="chip align-end">{u_.add}</button>
        </form>
      </section>

      <section className="card">
        <h2>{u_.changeMine}</h2>
        <form
          className="row"
          onSubmit={(e) => {
            e.preventDefault();
            api
              .changePassword(cur, next)
              .then(() => {
                setCur('');
                setNext('');
                setMsg(u_.changed);
              })
              .catch(onError);
          }}
        >
          <Field label={u_.current}>
            <input
              type="password"
              value={cur}
              onChange={(e) => setCur(e.target.value)}
              autoComplete="current-password"
              required
            />
          </Field>
          <Field label={u_.newPassword}>
            <input
              type="password"
              value={next}
              onChange={(e) => setNext(e.target.value)}
              autoComplete="new-password"
              minLength={8}
              required
            />
          </Field>
          <button className="chip align-end">{u_.change}</button>
        </form>
        {msg && <p className="ok">{msg}</p>}
      </section>
    </>
  );
}
