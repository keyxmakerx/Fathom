// Steward › Device reading › Monitoring (ADR-0115): the Prometheus and Alertmanager Fathom may read. Fathom only reads
// and keeps nothing: what is up and what is firing is asked while a design is open and shown, never stored, and Fathom
// never writes to either system. First contact ("Look") sends no credential and shows the one certificate; a Steward
// types its last 16 characters, and only then can a read send a login. A Prometheus counts only the jobs a Steward
// ticks as reachability: nothing is guessed from its job names.

import { useCallback, useEffect, useState } from 'react';

import { describeError } from '../../api/invitations';
import {
  MONITOR_WORDS,
  addMonitorSource,
  fetchMonitorSources,
  listJobs,
  lookAtSource,
  pinCertificate,
  removeMonitorSource,
  setCountedJobs,
  type JobCount,
  type MonitorAuth,
  type MonitorSource,
  type MonitorSystem,
  type NewMonitorSource,
} from '../../api/monitor';
import type { ReadRange } from '../../api/deviceRead';
import type { VaultEntry } from '../../api/vault';
import { inRange } from '../reading/ranges';
import { useVault } from '../vault/useVault';
import { Fingerprint, tail16, typedTail } from './NetBirdHostsSection';

/** At most this many jobs count as reachability for one Prometheus. */
export const MAX_COUNTED = 20;

/** Logins a source may be read with: a bearer token is an API login, basic sign-in is a login with a user and password; both ticked read-only and copied for Fathom. */
export function monitorLogins(entries: readonly VaultEntry[], auth: MonitorAuth): { id: string; name: string }[] {
  const kind = auth === 'basic' ? 'login' : 'api';
  return entries
    .filter((e) => auth !== 'none' && e.kind === kind && e.readOnly && e.fathom?.state === 'on')
    .map((e) => ({ id: e.id, name: e.name }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** What is wrong with a source before it is sent, or null. The server checks again and has the last word. */
export function monitorProblem(s: NewMonitorSource, ranges: readonly ReadRange[]): string | null {
  if (s.name.trim() === '') return 'Give the source a name, such as Prometheus in the lab.';
  const a = s.address.trim();
  if (!/^[0-9a-f.:]+$/i.test(a)) return 'The address is an IP address, such as 10.20.0.9. Fathom does not look names up.';
  if (!ranges.some((r) => inRange(a, r.cidr))) return 'The address must be inside a management range above.';
  if (s.port.trim() !== '' && !(/^\d{1,5}$/.test(s.port.trim()) && Number(s.port) >= 1 && Number(s.port) <= 65535)) return 'The port is a number from 1 to 65535.';
  const n = s.tlsName.trim();
  if (n !== '' && (/^[\d.]+$/.test(n) || !/^(?=.{3,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/i.test(n))) return 'The certificate’s name is a DNS name, such as prometheus.lab.';
  if (s.auth !== 'none' && s.login === '') return s.auth === 'basic' ? 'Choose the read-only login that holds the user and password.' : 'Choose the read-only API login that holds the token.';
  return null;
}

/** What is wrong with the typed certificate end before it is sent, or null. */
export function pinProblem(typed: string, source: MonitorSource): string | null {
  const t = typedTail(typed);
  if (t === '') return null;
  if (!/^[0-9a-f]{16}$/.test(t)) return 'It is the last 16 characters: eight pairs of hex digits.';
  const shown = [source.learned, source.confirmed].filter((k) => k !== '');
  if (!shown.some((k) => tail16(k) === t)) return 'That is not the end of a certificate Fathom was shown for this source. Look again, then copy the end of it.';
  return null;
}

/** The jobs list after a tick: at most 20, none twice. */
export function toggleJob(chosen: readonly string[], name: string): string[] {
  if (chosen.includes(name)) return chosen.filter((j) => j !== name);
  return chosen.length >= MAX_COUNTED ? [...chosen] : [...chosen, name];
}

const EMPTY: NewMonitorSource = { system: 'prometheus', name: '', address: '', port: '', tlsName: '', auth: 'none', login: '' };

const AUTH_WORDS: Readonly<Record<MonitorAuth, string>> = {
  none: 'No sign-in',
  basic: 'Basic: a user and password from the vault',
  bearer: 'Bearer token from the vault (for a proxy in front)',
};

export interface SourceCardProps {
  source: MonitorSource;
  loginName: string;
  looked: string | null;
  lookFailed: string | null;
  /** The jobs a credentialed read found, when it has been asked. */
  found: { jobs: JobCount[]; incomplete: boolean } | null;
  foundFailed: string | null;
  busy: boolean;
  onLook: () => void;
  onPin: (typed: string) => void;
  onFindJobs: () => void;
  onSaveJobs: (jobs: string[]) => void;
  onRemove: () => void;
}

export function SourceCard({ source, loginName, looked, lookFailed, found, foundFailed, busy, onLook, onPin, onFindJobs, onSaveJobs, onRemove }: SourceCardProps) {
  const shown = looked ?? (source.learned !== '' ? source.learned : null);
  const [typed, setTyped] = useState('');
  const [chosen, setChosen] = useState<string[]>(source.jobs);
  const problem = pinProblem(typed, source);
  const pinned = source.confirmed !== '';
  const offered = found ? found.jobs : [];
  const names = [...new Set([...offered.map((j) => j.name), ...chosen])];
  const sameJobs = chosen.length === source.jobs.length && chosen.every((j) => source.jobs.includes(j));
  return (
    <li className="nbh__card" data-testid="monitor-source" data-source-id={source.id}>
      <div className="nbh__head">
        <b>{source.name}</b>
        <span className="nbh__trust">{MONITOR_WORDS[source.system]}</span>
        <span className="org-mono nbh__where">
          https://{source.address}:{source.port}
          {source.tlsName ? ` (${source.tlsName})` : ''}
        </span>
        <button type="button" className="home__btn btn-small" disabled={busy} onClick={onRemove}>
          Remove
        </button>
      </div>
      <p className="org-field__hint">
        {AUTH_WORDS[source.auth]}
        {source.auth !== 'none' ? `: ${loginName}` : ''}.{' '}
        {pinned ? (
          <span className="nbh__ok">Certificate pinned: Fathom sends the login only to a host that shows it.</span>
        ) : (
          <span className="nbh__wait" data-testid="no-cert-pinned">
            No certificate pinned: Fathom sends no login yet.
          </span>
        )}
      </p>
      {pinned ? (
        <ul className="nbh__keys" data-testid="pinned-certificate">
          <li>
            <Fingerprint value={source.confirmed} />
          </li>
        </ul>
      ) : null}
      <div className="nbh__look">
        <button type="button" className="home__btn btn-small" disabled={busy} onClick={onLook} data-testid="look">
          {busy ? 'Looking…' : shown ? 'Look again' : 'Look'}
        </button>
        <span className="org-field__hint">First contact. Sends no login; it shows the certificate the system answers with.</span>
      </div>
      {lookFailed ? (
        <p className="home__error" role="alert">
          {lookFailed}
        </p>
      ) : null}
      {shown ? (
        <div className="nbh__confirm" data-testid="certificate-confirmation">
          <div className="org-field__label">The certificate Fathom was shown</div>
          <ul className="nbh__keys">
            <li data-testid="shown-key">
              <Fingerprint value={shown} />
            </li>
          </ul>
          <p className="org-field__hint">Type the last 16 characters, from the bold part, to trust this certificate. A system that shows another certificate later is stopped, and the new one is named so you can pin it.</p>
          <div className="nbh__inputs">
            <input className="org-input org-mono" aria-label="Certificate, last 16 characters" placeholder="0b38c9c03dc7edee" value={typed} onChange={(e) => setTyped(e.target.value)} />
            <button type="button" className="home__btn" disabled={busy || typedTail(typed) === '' || problem !== null} onClick={() => onPin(typedTail(typed))} data-testid="pin-certificate">
              Pin this certificate
            </button>
          </div>
          {problem ? <p className="org-field__hint">{problem}</p> : null}
        </div>
      ) : null}

      {source.system === 'prometheus' ? (
        <div className="monitor__jobs" data-testid="counted-jobs">
          <div className="org-field__label">Jobs that count as reachability</div>
          <p className="org-field__hint">
            A device is down when every target in these jobs is down. Tick only jobs that say whether a device answers, such as a ping or a blackbox probe. With none ticked Fathom shows nothing for this Prometheus.
          </p>
          <div className="nbh__look">
            <button type="button" className="home__btn btn-small" disabled={busy || !pinned} onClick={onFindJobs} data-testid="find-jobs">
              List its jobs
            </button>
            <span className="org-field__hint">{pinned ? 'Asks it which jobs it has, with the login above.' : 'Pin the certificate first.'}</span>
          </div>
          {foundFailed ? (
            <p className="home__error" role="alert">
              {foundFailed}
            </p>
          ) : null}
          {found?.incomplete ? <p className="org-field__hint">It has more jobs than the first 200 Fathom lists here.</p> : null}
          {names.length > 0 ? (
            <ul className="monitor__joblist">
              {names.map((n) => {
                const c = offered.find((j) => j.name === n);
                return (
                  <li key={n}>
                    <label>
                      <input type="checkbox" checked={chosen.includes(n)} disabled={busy || (!chosen.includes(n) && chosen.length >= MAX_COUNTED)} onChange={() => setChosen((x) => toggleJob(x, n))} />{' '}
                      <span className="org-mono">{n}</span>
                      {c ? <span className="org-field__hint"> · {c.targets} {c.targets === 1 ? 'target' : 'targets'}, {c.down} down now</span> : null}
                    </label>
                  </li>
                );
              })}
            </ul>
          ) : (
            <p className="org-field__hint">{source.jobs.length === 0 ? 'No job counted yet.' : ''}</p>
          )}
          <button type="button" className="home__btn" disabled={busy || sameJobs} onClick={() => onSaveJobs(chosen)} data-testid="save-jobs">
            Count {chosen.length === 0 ? 'no jobs' : chosen.length === 1 ? 'this job' : `these ${chosen.length} jobs`}
          </button>
        </div>
      ) : null}
    </li>
  );
}

export interface MonitorSourcesViewProps {
  sources: readonly MonitorSource[];
  logins: (auth: MonitorAuth) => { id: string; name: string }[];
  ranges: readonly ReadRange[];
  looked: Readonly<Record<string, string>>;
  lookFailed: Readonly<Record<string, string>>;
  found: Readonly<Record<string, { jobs: JobCount[]; incomplete: boolean }>>;
  foundFailed: Readonly<Record<string, string>>;
  busy: boolean;
  error: string | null;
  onAdd: (s: NewMonitorSource) => void;
  onRemove: (id: string) => void;
  onLook: (id: string) => void;
  onPin: (id: string, typed: string) => void;
  onFindJobs: (id: string) => void;
  onSaveJobs: (id: string, jobs: string[]) => void;
}

export function MonitorSourcesView(p: MonitorSourcesViewProps) {
  const [draft, setDraft] = useState<NewMonitorSource | null>(null);
  const set = (x: Partial<NewMonitorSource>) => setDraft((d) => ({ ...(d ?? EMPTY), ...x }));
  const problem = draft ? monitorProblem(draft, p.ranges) : null;
  const choices = draft ? p.logins(draft.auth) : [];
  return (
    <section className="org-page" data-testid="device-reading-monitoring">
      <div className="org-field__label">Monitoring: Prometheus and Alertmanager</div>
      <p className="org-field__hint">
        Fathom reads what these say is up and what is firing, and shows it on the canvas, on a device’s page and in “It’s down”. It keeps none of it, and it never writes to either system: no silence, no alert, no change.
        The reader makes a fixed list of GET calls, over https, to the address you give and nothing else.
      </p>
      {p.sources.length === 0 && draft === null ? <p className="org-field__hint">No Prometheus or Alertmanager is listed.</p> : null}
      {p.sources.length > 0 ? (
        <ul className="nbh__list">
          {p.sources.map((s) => (
            <SourceCard
              key={s.id}
              source={s}
              loginName={p.logins(s.auth).find((l) => l.id === s.login)?.name ?? 'a vault login'}
              looked={p.looked[s.id] ?? null}
              lookFailed={p.lookFailed[s.id] || null}
              found={p.found[s.id] ?? null}
              foundFailed={p.foundFailed[s.id] || null}
              busy={p.busy}
              onLook={() => p.onLook(s.id)}
              onPin={(t) => p.onPin(s.id, t)}
              onFindJobs={() => p.onFindJobs(s.id)}
              onSaveJobs={(j) => p.onSaveJobs(s.id, j)}
              onRemove={() => p.onRemove(s.id)}
            />
          ))}
        </ul>
      ) : null}
      {draft === null ? (
        <button type="button" className="home__btn btn-small" disabled={p.busy} onClick={() => setDraft(EMPTY)} data-testid="add-monitor">
          Add a Prometheus or Alertmanager
        </button>
      ) : (
        <div className="source-form" data-testid="monitor-form">
          <label className="org-field">
            <span className="org-field__label">System</span>
            <select className="org-input" value={draft.system} onChange={(e) => set({ system: e.target.value === 'alertmanager' ? ('alertmanager' as MonitorSystem) : 'prometheus' })}>
              <option value="prometheus">Prometheus</option>
              <option value="alertmanager">Alertmanager</option>
            </select>
          </label>
          <label className="org-field">
            <span className="org-field__label">Name</span>
            <input className="org-input" value={draft.name} placeholder="Prometheus in the lab" onChange={(e) => set({ name: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Address</span>
            <input className="org-input org-mono" value={draft.address} placeholder="10.20.0.9" onChange={(e) => set({ address: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Port, if not {draft.system === 'prometheus' ? '9090' : '9093'}</span>
            <input className="org-input org-mono" value={draft.port} onChange={(e) => set({ port: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Name on its certificate, if it is not the address</span>
            <input className="org-input org-mono" value={draft.tlsName} placeholder="prometheus.lab" onChange={(e) => set({ tlsName: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Sign-in</span>
            <select className="org-input" value={draft.auth} onChange={(e) => set({ auth: e.target.value === 'basic' ? 'basic' : e.target.value === 'bearer' ? 'bearer' : 'none', login: '' })}>
              {(['none', 'basic', 'bearer'] as const).map((a) => (
                <option key={a} value={a}>
                  {AUTH_WORDS[a]}
                </option>
              ))}
            </select>
          </label>
          {draft.auth !== 'none' ? (
            <label className="org-field">
              <span className="org-field__label">{draft.auth === 'basic' ? 'Login (user and password)' : 'API login (the token)'}</span>
              <select className="org-input" value={draft.login} onChange={(e) => set({ login: e.target.value })}>
                <option value="">Choose…</option>
                {choices.map((t) => (
                  <option key={t.id} value={t.id}>
                    {t.name}
                  </option>
                ))}
              </select>
            </label>
          ) : null}
          {draft.auth === 'basic' ? (
            <p className="org-field__hint">
              Prometheus’s own web configuration takes basic authentication (a bcrypt-hashed password) and TLS client certificates, both marked experimental; it takes no bearer token. Add the user and password to the vault as a login and tick “This is a read-only account”.
            </p>
          ) : null}
          {draft.auth === 'bearer' ? (
            <p className="org-field__hint">
              A bearer token is for a proxy in front of Prometheus or Alertmanager, not for either itself. Add the token to the vault as an API login and tick “This is a read-only account”. You must be able to open the login yourself.
            </p>
          ) : null}
          {draft.auth !== 'none' && choices.length === 0 ? <p className="org-field__hint">No read-only login of that kind is in the vault yet.</p> : null}
          {problem ? <p className="org-field__hint">{problem}</p> : null}
          <div className="source-form__actions">
            <button
              type="button"
              className="home__btn"
              disabled={p.busy || problem !== null}
              onClick={() => {
                p.onAdd(draft);
                setDraft(null);
              }}
            >
              Add
            </button>
            <button type="button" className="home__btn btn-quiet" disabled={p.busy} onClick={() => setDraft(null)}>
              Cancel
            </button>
          </div>
        </div>
      )}
      {p.error ? (
        <p className="home__error" role="alert">
          {p.error}
        </p>
      ) : null}
    </section>
  );
}

export function MonitorSources({ organisationId, ranges }: { organisationId: string; ranges: readonly ReadRange[] }) {
  const vault = useVault(organisationId);
  const entries = vault.load.status === 'ready' ? vault.load.value.entries : [];
  const [sources, setSources] = useState<MonitorSource[] | null>(null);
  const [looked, setLooked] = useState<Record<string, string>>({});
  const [lookFailed, setLookFailed] = useState<Record<string, string>>({});
  const [found, setFound] = useState<Record<string, { jobs: JobCount[]; incomplete: boolean }>>({});
  const [foundFailed, setFoundFailed] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const reload = useCallback(() => {
    fetchMonitorSources(organisationId).then(setSources, (e: unknown) => setError(describeError(e)));
  }, [organisationId]);
  useEffect(reload, [reload]);
  if (sources === null) return error ? <p className="home__error">{error}</p> : null;
  const run = (p: Promise<unknown>) => {
    setBusy(true);
    setError(null);
    p.then(
      () => {
        setBusy(false);
        reload();
      },
      (e: unknown) => {
        setError(describeError(e));
        setBusy(false);
      },
    );
  };
  return (
    <MonitorSourcesView
      sources={sources}
      logins={(auth) => monitorLogins(entries, auth)}
      ranges={ranges}
      looked={looked}
      lookFailed={lookFailed}
      found={found}
      foundFailed={foundFailed}
      busy={busy}
      error={error}
      onAdd={(s) => run(addMonitorSource(organisationId, s))}
      onRemove={(id) => run(removeMonitorSource(organisationId, id))}
      onPin={(id, typed) => run(pinCertificate(organisationId, id, typed))}
      onSaveJobs={(id, jobs) => run(setCountedJobs(organisationId, id, jobs))}
      onLook={(id) =>
        run(
          lookAtSource(organisationId, id).then((a) => {
            setLookFailed((f) => ({ ...f, [id]: a.outcome === 'failed' ? (a.failure?.message ?? 'The system did not answer.') : '' }));
            if (a.certificate) setLooked((l) => ({ ...l, [id]: a.certificate! }));
          }),
        )
      }
      onFindJobs={(id) =>
        run(
          listJobs(organisationId, id).then((a) => {
            setFoundFailed((f) => ({ ...f, [id]: a.failure ? a.failure.message : '' }));
            if (!a.failure) setFound((x) => ({ ...x, [id]: { jobs: a.jobs, incomplete: a.incomplete } }));
          }),
        )
      }
    />
  );
}
