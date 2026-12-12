// Steward › Sites and devices › Log shipping (sign-off d49, issue #49). Sends this organisation's
// trail to the Steward's own log server, over syslog on TLS (RFC 5425, port 6514) or as JSON over
// HTTPS, to a host the server's operator lists. The log server's certificate is pinned: the Steward
// fetches it, compares the fingerprint, and accepts it. Turning shipping on, off or pointing it
// elsewhere is itself an entry in the organisation's trail.

import { useCallback, useEffect, useState } from 'react';

import { describeError } from '../../api/invitations';
import {
  DEFAULT_PORT,
  fetchLogShipping,
  lookAtCertificate,
  saveLogShipping,
  droppedWords,
  sendTest,
  type LogShipping,
  type ShipLevel,
  type ShipRequest,
  type ShipTransport,
} from '../../api/logShipping';
import type { VaultEntry } from '../../api/vault';
import { useVault } from '../vault/useVault';
import { dateTimeLabel } from './model';

type Load = { status: 'loading' } | { status: 'error'; message: string } | { status: 'ready'; value: LogShipping };

export const LEVEL_WORDS: { level: ShipLevel; words: string }[] = [
  { level: 'names', words: 'Who, when, which design, what kind of change, and the thing’s name' },
  { level: 'kinds', words: 'Who, when, which design and the kind of change only' },
  { level: 'values', words: 'All of that, and the old and new values of layout fields' },
];

/** A login whose password is a log server's token: an API login copied for Fathom to use. */
export interface TokenLogin {
  id: string;
  name: string;
}

export function tokenLogins(entries: readonly VaultEntry[]): TokenLogin[] {
  return entries
    .filter((e) => e.kind === 'api' && e.fathom?.state === 'on')
    .map((e) => ({ id: e.id, name: e.name }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

interface Draft {
  on: boolean;
  transport: ShipTransport;
  host: string;
  port: string;
  path: string;
  level: ShipLevel;
  pin: string | null;
  credential: string;
}

export function draftOf(v: LogShipping): Draft {
  const s = v.settings;
  return s
    ? { on: s.on, transport: s.transport, host: s.host, port: String(s.port), path: s.path, level: s.level, pin: s.pin, credential: s.credential ?? '' }
    : { on: false, transport: 'syslog_tls', host: v.hosts[0] ?? '', port: '', path: '', level: 'names', pin: null, credential: '' };
}

/** Pure: the request a draft means, or the first problem in words. */
export function requestOf(d: Draft, hosts: readonly string[]): { req: ShipRequest } | { problem: string } {
  const host = d.host.trim().toLowerCase();
  if (host === '') return { problem: 'Type the log server’s name.' };
  if (!hosts.includes(host)) return { problem: 'That host is not one this server’s operator lists. Ask them to add it.' };
  const t = d.port.trim();
  const port = t === '' ? DEFAULT_PORT[d.transport] : /^\d{1,5}$/.test(t) ? Number(t) : NaN;
  if (!(port >= 1 && port <= 65535)) return { problem: 'The port is 1 to 65535.' };
  const path = d.path.trim();
  if (d.transport === 'https_json' && !/^\/[\x21-\x7e]*$/.test(path)) return { problem: 'HTTPS needs the path the log server takes posts on, such as /api/v1/logs.' };
  if (d.on && d.pin === null) return { problem: 'Fetch the certificate and accept it before turning shipping on.' };
  if (d.on && d.transport === 'https_json' && d.credential === '') return { problem: 'Choose the vault login that holds the log server’s token.' };
  return {
    req: {
      on: d.on,
      transport: d.transport,
      host,
      port,
      path: d.transport === 'https_json' ? path : '',
      level: d.level,
      pin: d.pin,
      credential: d.transport === 'https_json' && d.credential !== '' ? d.credential : null,
    },
  };
}

/** How the last send went, in words, or null before anything was tried. */
export function lastWords(v: LogShipping): string | null {
  const s = v.settings;
  if (!s || s.lastTryAt === null) return null;
  const at = dateTimeLabel(Math.floor(s.lastTryAt / 1000));
  const waiting = v.waiting === 1 ? '1 entry waits' : `${v.waiting} entries wait`;
  if (s.lastError) return `Last try ${at}: not sent. ${s.lastError}. ${waiting} in Fathom and go in order when it answers.`;
  return `Last sent ${at}, received. ${waiting}. While the log server is down, entries wait in Fathom and are sent in order.`;
}

/** The page, given what the server answered. Separate so a test can render it without a server. */
export function LogShippingView({
  data,
  logins,
  busy,
  error,
  notice,
  look,
  onLook,
  onSave,
  onTest,
}: {
  data: LogShipping;
  logins: readonly TokenLogin[];
  busy: boolean;
  error: string | null;
  notice: string | null;
  /** What the last Fetch certificate answered, for the host and port it was asked about. */
  look: { host: string; port: number; fingerprint: string } | { error: string } | null;
  onLook: (host: string, port: number, transport: ShipTransport) => void;
  onSave: (req: ShipRequest) => void;
  onTest: () => void;
}) {
  const [d, setD] = useState<Draft>(() => draftOf(data));
  const edit = (patch: Partial<Draft>) => setD((x) => ({ ...x, ...patch }));
  const parsed = requestOf(d, data.hosts);
  const problem = 'problem' in parsed ? parsed.problem : null;
  const port = 'req' in parsed ? parsed.req.port : DEFAULT_PORT[d.transport];
  const offered = look && 'fingerprint' in look && look.host === d.host.trim().toLowerCase() && look.port === port ? look.fingerprint : null;
  const saved = data.settings;
  const noHosts = data.hosts.length === 0;
  const last = lastWords(data);

  return (
    <section className="org-page" data-testid="steward-log-shipping">
      <div className="org-page__title">Log shipping</div>
      <p className="org-field__hint">
        Sends this organisation’s trail to your own log server as each entry is sealed. The whole server’s feed stays with whoever runs the
        server.
      </p>
      {noHosts && (
        <p className="home__error" role="status" data-testid="log-shipping-no-hosts">
          This server’s operator has not listed any log server, so shipping cannot be turned on. They list the hosts Fathom may send to with
          FATHOM_LOG_SHIPPING_HOSTS.
        </p>
      )}
      <dl className="org-facts org-ship">
        <dt>Send as</dt>
        <dd>
          <span className="btn-group" role="group" aria-label="Send as">
            {(['syslog_tls', 'https_json'] as const).map((t) => (
              <button
                key={t}
                type="button"
                className="btn-small"
                aria-pressed={d.transport === t}
                disabled={busy}
                data-testid={`log-shipping-${t}`}
                onClick={() => edit({ transport: t, pin: t === d.transport ? d.pin : null })}
              >
                {t === 'syslog_tls' ? 'Syslog over TLS' : 'HTTPS, JSON'}
              </button>
            ))}
          </span>
        </dd>
        <dt>Server</dt>
        <dd className="org-ship__server">
          <input
            className="org-input org-mono"
            aria-label="Log server"
            list="log-shipping-hosts"
            value={d.host}
            placeholder={data.hosts[0] ?? 'logs.example.org'}
            maxLength={253}
            disabled={busy || noHosts}
            onChange={(e) => edit({ host: e.target.value, pin: null })}
          />
          <datalist id="log-shipping-hosts">
            {data.hosts.map((h) => (
              <option key={h} value={h} />
            ))}
          </datalist>
          <span aria-hidden="true">:</span>
          <input
            className="org-input org-mono org-ship__port"
            aria-label="Port"
            inputMode="numeric"
            value={d.port}
            placeholder={String(DEFAULT_PORT[d.transport])}
            disabled={busy || noHosts}
            onChange={(e) => edit({ port: e.target.value, pin: null })}
          />
          {d.transport === 'https_json' && (
            <input
              className="org-input org-mono"
              aria-label="Path"
              value={d.path}
              placeholder="/api/v1/logs"
              maxLength={512}
              disabled={busy}
              onChange={(e) => edit({ path: e.target.value })}
            />
          )}
        </dd>
        <dt>Its certificate</dt>
        <dd data-testid="log-shipping-certificate">
          {d.pin ? (
            <>
              <span className="org-mono org-ship__fp">SHA-256 {d.pin}</span>
              <span className="org-field__hint"> · pinned. A renewed certificate stops shipping until you accept the new one.</span>
            </>
          ) : offered ? (
            <>
              <span className="org-mono org-ship__fp">SHA-256 {offered}</span>
              <p className="org-field__hint">
                Compare this with the fingerprint your log server shows for its own certificate. Accept it only if they match.
              </p>
              <button type="button" className="org-btn btn-small" disabled={busy} data-testid="log-shipping-accept" onClick={() => edit({ pin: offered })}>
                Accept this certificate
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                className="org-btn btn-small"
                disabled={busy || noHosts || 'problem' in parsed && parsed.problem.startsWith('That host')}
                data-testid="log-shipping-look"
                onClick={() => onLook(d.host.trim().toLowerCase(), port, d.transport)}
              >
                Fetch the certificate
              </button>
              <span className="org-field__hint"> Connects, reads the certificate, and closes before anything is sent.</span>
              {look && 'error' in look && (
                <p className="home__error" role="alert">
                  {look.error}
                </p>
              )}
            </>
          )}
        </dd>
        {d.transport === 'https_json' && (
          <>
            <dt>Token</dt>
            <dd>
              <select
                className="org-input"
                aria-label="Token login"
                value={d.credential}
                disabled={busy}
                onChange={(e) => edit({ credential: e.target.value })}
              >
                <option value="">Choose a vault login</option>
                {logins.map((l) => (
                  <option key={l.id} value={l.id}>
                    {l.name}
                  </option>
                ))}
                {d.credential && !logins.some((l) => l.id === d.credential) ? <option value={d.credential}>A login no longer offered</option> : null}
              </select>
              <p className="org-field__hint">An API login you hold, copied for Fathom to use. Its password is sent as the bearer token, only to this host and certificate; if the login changes, shipping stops until you choose it again.</p>
            </dd>
          </>
        )}
        <dt>What is sent</dt>
        <dd role="radiogroup" aria-label="What is sent">
          {LEVEL_WORDS.map(({ level, words }) => (
            <label key={level} className="org-radio">
              <input type="radio" name="log-shipping-level" checked={d.level === level} disabled={busy} onChange={() => edit({ level })} />
              <span>{words}</span>
            </label>
          ))}
        </dd>
        <dt>Never sent</dt>
        <dd>Note and doc text, login fields, serial numbers, files. No credential is ever in the trail.</dd>
        <dt>Allowed by the operator</dt>
        <dd>
          {data.hosts.length > 0 ? (
            data.hosts.map((h) => (
              <span key={h} className="org-ship__host org-mono">
                {h}
              </span>
            ))
          ) : (
            <span className="home__muted">None</span>
          )}
          <span className="org-field__hint"> · whoever runs the server lists the hosts Fathom may send to</span>
        </dd>
      </dl>
      <label className="org-radio">
        <input type="checkbox" data-testid="log-shipping-on" checked={d.on} disabled={busy || (noHosts && !saved?.on)} onChange={(e) => edit({ on: e.target.checked })} />
        <span>Send this organisation’s trail to this log server</span>
      </label>
      {last && (
        <p className={saved?.lastError ? 'home__error' : 'org-ship__ok'} role="status" data-testid="log-shipping-last">
          {last}
        </p>
      )}
      {saved && saved.dropped > 0 && (
        <p className="home__error" role="status">
          {saved.dropped} {saved.dropped === 1 ? 'entry was' : 'entries were'} never sent: waiting longer than {data.maxAgeDays} days, past the
          limit, or meant for a host shipping no longer goes to.
        </p>
      )}
      {problem && d.host.trim() !== '' && (
        <p className="home__error" role="alert" data-testid="log-shipping-problem">
          {problem}
        </p>
      )}
      {error && (
        <p className="home__error" role="alert">
          {error}
        </p>
      )}
      {notice && (
        <p className="org-field__hint" role="status">
          {notice}
        </p>
      )}
      <div className="org-ship__actions">
        <button
          type="button"
          className="org-btn btn-main"
          data-testid="log-shipping-save"
          disabled={busy || problem !== null}
          onClick={() => 'req' in parsed && onSave(parsed.req)}
        >
          Save
        </button>
        <button type="button" className="org-btn" data-testid="log-shipping-test" disabled={busy || !saved?.pin} onClick={onTest}>
          Send a test entry
        </button>
        <span className="org-field__hint">Turning it on, off, or pointing it elsewhere is itself an entry in the organisation’s trail.</span>
      </div>
      {saved && saved.setAt > 0 && (
        <p className="org-field__hint" data-testid="log-shipping-set">
          Last changed {dateTimeLabel(Math.floor(saved.setAt / 1000))}.
        </p>
      )}
    </section>
  );
}

export function LogShippingPage({ organisationId }: { organisationId: string }) {
  const vault = useVault(organisationId);
  const logins = vault.load.status === 'ready' ? tokenLogins(vault.load.value.entries) : [];
  const [load, setLoad] = useState<Load>({ status: 'loading' });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [look, setLook] = useState<{ host: string; port: number; fingerprint: string } | { error: string } | null>(null);
  const [round, setRound] = useState(0);

  const reload = useCallback(
    () =>
      fetchLogShipping(organisationId).then(
        (value) => setLoad({ status: 'ready', value }),
        (e: unknown) => setLoad({ status: 'error', message: describeError(e) }),
      ),
    [organisationId],
  );
  useEffect(() => {
    void reload();
  }, [reload]);

  const run = (work: Promise<unknown>) => {
    setBusy(true);
    setError(null);
    setNotice(null);
    work.then(
      () => setBusy(false),
      (e: unknown) => {
        setError(describeError(e));
        setBusy(false);
      },
    );
  };

  if (load.status === 'loading') return <p className="home__muted">Loading…</p>;
  if (load.status === 'error') {
    return (
      <section className="org-page">
        <div className="org-page__title">Log shipping</div>
        <p className="home__error" role="alert">
          {load.message}
        </p>
      </section>
    );
  }
  return (
    <LogShippingView
      key={round}
      data={load.value}
      logins={logins}
      busy={busy}
      error={error}
      notice={notice}
      look={look}
      onLook={(host, port, transport) =>
        run(
          lookAtCertificate(organisationId, host, port, transport).then((answer) => {
            setLook('fingerprint' in answer ? { host, port, fingerprint: answer.fingerprint } : answer);
          }),
        )
      }
      onSave={(req) =>
        run(
          saveLogShipping(organisationId, req).then(({ changed, dropped }) => {
            setNotice(
              !changed ? 'Nothing had changed.' : dropped > 0 ? `Saved, and recorded in the trail. ${droppedWords(dropped, req.on)}` : 'Saved, and recorded in the trail.',
            );
            // The form starts again from what the server now holds.
            return reload().then(() => setRound((r) => r + 1));
          }),
        )
      }
      onTest={() =>
        run(
          sendTest(organisationId).then((r) => {
            setNotice(r.ok ? 'Test entry sent, and the log server took it.' : null);
            if (!r.ok) setError(`The test entry was not sent. ${r.error ?? ''}`.trim());
            return reload();
          }),
        )
      }
    />
  );
}
