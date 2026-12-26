// Steward › Device reading › NetBird (ADR-0114): the NetBird management APIs Fathom may read, and the step that matters
// most: a Steward confirms what Fathom was SHOWN before any token is sent. First contact ("Look") sends nothing; it shows
// the certificate and, for a chain to a root Fathom ships, the issuing key. The Steward types the last 16 characters of each
// key they want to trust (up to four issuing keys, since Let's Encrypt rotates among four), and only then can a read send
// the token. NetBird Cloud is a public name, so adding one needs a Steward to turn named public hosts on first.

import { useCallback, useEffect, useState } from 'react';

import { describeError } from '../../api/invitations';
import {
  addNetBirdHost,
  confirmKeys,
  fetchNetBirdHosts,
  lookAtHost,
  removeNetBirdHost,
  setHostRoutes,
  setPublicHosts,
  type Learned,
  type NetBirdHost,
  type NewNetBirdHost,
} from '../../api/netbirdHosts';
import type { ReadRange } from '../../api/deviceRead';
import { inRange } from '../reading/ranges';
import { useVault } from '../vault/useVault';
import { tokenLogins } from './DiscoverySections';

/** The last 16 hex characters of a fingerprint written `AB:CD:…`, lower case. */
export function tail16(fingerprint: string): string {
  return fingerprint.replace(/:/g, '').toLowerCase().slice(-16);
}

/** What a Steward typed, reduced to hex: no colons or spaces, lower case. */
export function typedTail(typed: string): string {
  return typed.replace(/[\s:]/g, '').toLowerCase();
}

/** `AB:CD:…:EF` with the part a Steward types in bold, as two strings. */
export function splitFingerprint(fingerprint: string): { head: string; tail: string } {
  const parts = fingerprint.split(':');
  return { head: parts.slice(0, -8).join(':') + (parts.length > 8 ? ':' : ''), tail: parts.slice(-8).join(':') };
}

export interface Candidate {
  key: string;
  /** The issuer's name, or "the certificate". */
  name: string;
}

/** The keys Fathom may be told to trust now: what the last Look showed, and what is confirmed already. */
export function candidates(host: NetBirdHost, looked: Learned | null): Candidate[] {
  const shown = looked ?? host.learned;
  const out: Candidate[] = [];
  const add = (key: string, name: string) => {
    if (!out.some((c) => c.key === key)) out.push({ key, name });
  };
  if (shown) {
    if (host.trust === 'exact') {
      if (shown.certificate) add(shown.certificate, 'the certificate');
    } else for (const i of shown.issuers) add(i.key, i.name || 'an issuing key');
  }
  for (const c of host.confirmed) add(c, host.trust === 'exact' ? 'the certificate' : 'an issuing key');
  return out;
}

/** What is wrong with the typed keys before they are sent, or null. The server checks again and has the last word. */
export function keysProblem(typed: readonly string[], host: NetBirdHost, options: readonly Candidate[]): string | null {
  const limit = host.trust === 'exact' ? 1 : 4;
  const tails = typed.map(typedTail).filter((t) => t !== '');
  if (tails.length > limit) return host.trust === 'exact' ? 'A pinned certificate is one certificate.' : 'A host holds at most four issuing keys.';
  for (const t of tails) {
    if (!/^[0-9a-f]{16}$/.test(t)) return 'Each key is its last 16 characters: eight pairs of hex digits.';
    if (options.filter((c) => tail16(c.key) === t).length !== 1) return 'That is not the end of a key Fathom was shown for this host. Look again, then copy the end of the key.';
  }
  return null;
}

/** What is wrong with a host before it is sent, or null. */
export function hostProblem(h: NewNetBirdHost, ranges: readonly ReadRange[], publicHostsOn: boolean): string | null {
  if (h.name.trim() === '') return 'Give the host a name, such as NetBird Cloud.';
  const host = h.host.trim().toLowerCase();
  if (/^[\d.]+$/.test(host) || !/^(?=.{3,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(host)) return 'The host is a DNS name, such as api.netbird.io.';
  const a = h.address.trim();
  if (a === '') {
    if (!publicHostsOn) return 'Turn on named public hosts first, or give the address of a self-hosted NetBird inside a management range.';
  } else {
    if (!/^[0-9a-f.:]+$/i.test(a)) return 'The address is an IP address, such as 10.20.0.5.';
    if (!ranges.some((r) => inRange(a, r.cidr))) return 'The address must be inside a management range above.';
  }
  if (h.login === '') return 'Choose the read-only API token.';
  return null;
}

const EMPTY: NewNetBirdHost = { name: '', host: '', address: '', trust: 'public_ca', routes: false, login: '' };

export function Fingerprint({ value }: { value: string }) {
  const { head, tail } = splitFingerprint(value);
  return (
    <span className="org-mono nbh__fp">
      {head}
      <b className="nbh__tail">{tail}</b>
    </span>
  );
}

export interface HostCardProps {
  host: NetBirdHost;
  tokenName: string;
  looked: Learned | null;
  lookFailed: string | null;
  busy: boolean;
  onLook: () => void;
  onConfirm: (keys: string[]) => void;
  onRoutes: (on: boolean) => void;
  onRemove: () => void;
}

export function HostCard({ host, tokenName, looked, lookFailed, busy, onLook, onConfirm, onRoutes, onRemove }: HostCardProps) {
  const options = candidates(host, looked);
  const slots = host.trust === 'exact' ? 1 : 4;
  const [typed, setTyped] = useState<string[]>([]);
  const filled = typed.filter((t) => typedTail(t) !== '');
  const problem = keysProblem(typed, host, options);
  const where = host.address === null ? `https://${host.host} (a public name)` : `https://${host.host} at ${host.address}`;
  const confirmed = host.confirmed.length > 0;
  return (
    <li className="nbh__card" data-testid="netbird-host" data-host-id={host.id}>
      <div className="nbh__head">
        <b>{host.name}</b>
        <span className="org-mono nbh__where">{where}</span>
        <span className="nbh__trust">{host.trust === 'exact' ? 'One certificate' : 'Issuing keys'}</span>
        <button type="button" className="home__btn btn-small" disabled={busy} onClick={onRemove}>
          Remove
        </button>
      </div>
      <p className="org-field__hint">
        Token: {tokenName}. {confirmed ? <span className="nbh__ok">{host.confirmed.length === 1 ? 'One key confirmed' : `${host.confirmed.length} keys confirmed`}: Fathom sends the token to a host that shows it.</span> : <span className="nbh__wait" data-testid="no-key-confirmed">No key confirmed: Fathom sends no token yet.</span>}
      </p>

      {confirmed ? (
        <ul className="nbh__keys" data-testid="confirmed-keys">
          {host.confirmed.map((c) => (
            <li key={c}>
              <Fingerprint value={c} />
              <button type="button" className="home__btn btn-small" disabled={busy} onClick={() => onConfirm(host.confirmed.filter((x) => x !== c).map(tail16))}>
                Stop trusting
              </button>
            </li>
          ))}
        </ul>
      ) : null}

      <div className="nbh__look">
        <button type="button" className="home__btn btn-small" disabled={busy} onClick={onLook} data-testid="look">
          {busy ? 'Looking…' : options.length > 0 ? 'Look again' : 'Look'}
        </button>
        <span className="org-field__hint">First contact. Sends no token; it shows what the host answers with.</span>
      </div>
      {lookFailed ? (
        <p className="home__error" role="alert">
          {lookFailed}
        </p>
      ) : null}

      {options.length > 0 ? (
        <div className="nbh__confirm" data-testid="key-confirmation">
          <div className="org-field__label">{host.trust === 'exact' ? 'The certificate Fathom was shown' : 'The issuing keys Fathom was shown'}</div>
          <ul className="nbh__keys">
            {options.map((c) => (
              <li key={c.key} data-testid="shown-key">
                <span className="nbh__who">{c.name}</span>
                <Fingerprint value={c.key} />
              </li>
            ))}
          </ul>
          <p className="org-field__hint">
            {host.trust === 'exact'
              ? 'Type the last 16 characters of the certificate to trust it.'
              : 'Type the last 16 characters of each key you trust, from the bold part. A host that renews under any of them is read; one under another key is stopped, with the key named so you can add it.'}
          </p>
          <div className="nbh__inputs">
            {Array.from({ length: slots }, (_, i) => (
              <input
                key={i}
                className="org-input org-mono"
                aria-label={`Key ${i + 1}, last 16 characters`}
                placeholder="0b38c9c03dc7edee"
                value={typed[i] ?? ''}
                onChange={(e) => setTyped((t) => Object.assign([...t], { [i]: e.target.value }))}
              />
            ))}
            <button type="button" className="home__btn" disabled={busy || filled.length === 0 || problem !== null} onClick={() => onConfirm(filled.map(typedTail))} data-testid="confirm-keys">
              Confirm {filled.length === 0 ? '' : filled.length === 1 ? 'this key' : `these ${filled.length} keys`}
            </button>
          </div>
          {problem && filled.length > 0 ? <p className="org-field__hint">{problem}</p> : null}
        </div>
      ) : null}

      <label className="nbh__routes">
        <input type="checkbox" checked={host.routes} disabled={busy} onChange={(e) => onRoutes(e.target.checked)} />
        Also read routes (NetBird’s older route list; off unless you need it)
      </label>
    </li>
  );
}

export interface NetBirdHostsViewProps {
  publicHosts: boolean;
  hosts: readonly NetBirdHost[];
  tokens: readonly { id: string; name: string }[];
  ranges: readonly ReadRange[];
  looked: Readonly<Record<string, Learned>>;
  lookFailed: Readonly<Record<string, string>>;
  busy: boolean;
  error: string | null;
  onPublic: (on: boolean) => void;
  onAdd: (h: NewNetBirdHost) => void;
  onRemove: (id: string) => void;
  onLook: (id: string) => void;
  onConfirm: (id: string, keys: string[]) => void;
  onRoutes: (id: string, on: boolean) => void;
}

export function NetBirdHostsView(p: NetBirdHostsViewProps) {
  const [draft, setDraft] = useState<NewNetBirdHost | null>(null);
  const set = (x: Partial<NewNetBirdHost>) => setDraft((d) => ({ ...(d ?? EMPTY), ...x }));
  const problem = draft ? hostProblem(draft, p.ranges, p.publicHosts) : null;
  return (
    <section className="org-page" data-testid="device-reading-netbird">
      <div className="org-field__label">NetBird</div>
      <p className="org-field__hint">
        A NetBird the reader may ask, with the read-only token of a service user whose role is Auditor, from the vault. The reader makes
        a fixed list of GET calls and nothing else, and copies only names, groups, policies, resources and what is on, never a key,
        password or address a peer connects from. A reading is shown for you to accept in the VPN screen; nothing is applied on its own.
      </p>
      <label className="nbh__public">
        <input type="checkbox" checked={p.publicHosts} disabled={p.busy} onChange={(e) => p.onPublic(e.target.checked)} data-testid="public-hosts" />
        Allow named public hosts (NetBird Cloud). Off, Fathom contacts no public name.
      </label>
      {p.hosts.length === 0 && draft === null ? <p className="org-field__hint">No NetBird is listed.</p> : null}
      {p.hosts.length > 0 ? (
        <ul className="nbh__list">
          {p.hosts.map((h) => (
            <HostCard
              key={h.id}
              host={h}
              tokenName={p.tokens.find((t) => t.id === h.login)?.name ?? 'a vault login'}
              looked={p.looked[h.id] ?? null}
              lookFailed={p.lookFailed[h.id] ?? null}
              busy={p.busy}
              onLook={() => p.onLook(h.id)}
              onConfirm={(keys) => p.onConfirm(h.id, keys)}
              onRoutes={(on) => p.onRoutes(h.id, on)}
              onRemove={() => p.onRemove(h.id)}
            />
          ))}
        </ul>
      ) : null}
      {draft === null ? (
        <button type="button" className="home__btn btn-small" disabled={p.busy} onClick={() => setDraft(EMPTY)} data-testid="add-netbird">
          Add NetBird
        </button>
      ) : (
        <div className="source-form" data-testid="netbird-form">
          <label className="org-field">
            <span className="org-field__label">Name</span>
            <input className="org-input" value={draft.name} placeholder="NetBird Cloud" onChange={(e) => set({ name: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Host name</span>
            <input className="org-input org-mono" value={draft.host} placeholder="api.netbird.io" onChange={(e) => set({ host: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Address, for a self-hosted NetBird</span>
            <input className="org-input org-mono" value={draft.address} placeholder="blank for a public name" onChange={(e) => set({ address: e.target.value, trust: e.target.value.trim() === '' ? 'public_ca' : 'exact' })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">How its certificate is trusted</span>
            <select className="org-input" value={draft.trust} onChange={(e) => set({ trust: e.target.value === 'exact' ? 'exact' : 'public_ca' })}>
              <option value="public_ca">Issuing keys (a certificate that renews)</option>
              <option value="exact">One certificate (self-signed or long-lived)</option>
            </select>
          </label>
          <label className="org-field">
            <span className="org-field__label">Auditor token</span>
            <select className="org-input" value={draft.login} onChange={(e) => set({ login: e.target.value })}>
              <option value="">Choose…</option>
              {p.tokens.map((t) => (
                <option key={t.id} value={t.id}>
                  {t.name}
                </option>
              ))}
            </select>
          </label>
          {p.tokens.length === 0 ? (
            <p className="org-field__hint">
              In NetBird, add a service user with the Auditor role and make a token for it. Add the token to the vault as an API login, tick
              &quot;This is a read-only account&quot; and copy it for Fathom. Fathom never makes the token.
            </p>
          ) : null}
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
              Add NetBird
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

export function NetBirdHosts({ organisationId, ranges }: { organisationId: string; ranges: readonly ReadRange[] }) {
  const vault = useVault(organisationId);
  const tokens = vault.load.status === 'ready' ? tokenLogins(vault.load.value.entries) : [];
  const [state, setState] = useState<{ publicHosts: boolean; hosts: NetBirdHost[] } | null>(null);
  const [looked, setLooked] = useState<Record<string, Learned>>({});
  const [lookFailed, setLookFailed] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const reload = useCallback(() => {
    fetchNetBirdHosts(organisationId).then(setState, (e: unknown) => setError(describeError(e)));
  }, [organisationId]);
  useEffect(reload, [reload]);
  if (state === null) return error ? <p className="home__error">{error}</p> : null;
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
    <NetBirdHostsView
      publicHosts={state.publicHosts}
      hosts={state.hosts}
      tokens={tokens}
      ranges={ranges}
      looked={looked}
      lookFailed={lookFailed}
      busy={busy}
      error={error}
      onPublic={(on) => run(setPublicHosts(organisationId, on))}
      onAdd={(h) => run(addNetBirdHost(organisationId, h))}
      onRemove={(id) => run(removeNetBirdHost(organisationId, id))}
      onRoutes={(id, on) => run(setHostRoutes(organisationId, id, on))}
      onConfirm={(id, keys) => run(confirmKeys(organisationId, id, keys))}
      onLook={(id) =>
        run(
          lookAtHost(organisationId, id).then((a) => {
            setLookFailed((f) => ({ ...f, [id]: a.outcome === 'failed' ? `${a.failure?.message ?? 'The host did not answer.'}` : '' }));
            if (a.learned) setLooked((l) => ({ ...l, [id]: a.learned! }));
          }),
        )
      }
    />
  );
}
