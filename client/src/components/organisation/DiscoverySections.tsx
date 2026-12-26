// Steward › Device reading, below the approval list (sign-off research-discovery-status): the monitoring sources
// Fathom may read, and a sweep of one range for SNMPv3 agents. Both are a Steward's alone and both stay inside the
// ranges above. A source is read by the reader, never by this server, with a read-only API token from the vault;
// a sweep sends only SNMPv3's first-contact discovery message, which carries no login, and what answered waits on
// the approval list above before anything is read from it.

import { useCallback, useEffect, useState } from 'react';

import { addSource, DEFAULT_PATH, fetchSources, removeSource, sweep, sweepProblem, type NewSource, type Source, type SweepAnswer } from '../../api/discovery';
import type { ReadRange } from '../../api/deviceRead';
import { describeError } from '../../api/invitations';
import type { VaultEntry } from '../../api/vault';
import { inRange } from '../reading/ranges';
import { useVault } from '../vault/useVault';
import { dateTimeLabel } from './model';

/** A token a Steward may give a source: an API login, ticked read-only, copied for Fathom to use. */
export function tokenLogins(entries: readonly VaultEntry[]): { id: string; name: string }[] {
  return entries
    .filter((e) => e.kind === 'api' && e.readOnly && e.fathom?.state === 'on')
    .map((e) => ({ id: e.id, name: e.name }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

const EMPTY: NewSource = { name: '', address: '', port: 443, path: DEFAULT_PATH, tlsName: '', ca: '', login: '' };

/** What is wrong with a source before it is sent, or null. The server checks again and has the last word. */
export function sourceProblem(s: NewSource, ranges: readonly ReadRange[]): string | null {
  if (s.name.trim() === '') return 'Give the source a name.';
  const a = s.address.trim();
  if (!/^[0-9a-f.:]+$/i.test(a)) return 'The address is an IP address, such as 10.20.0.5.';
  if (!ranges.some((r) => inRange(a, r.cidr))) return 'The address must be inside a management range above.';
  if (!Number.isInteger(s.port) || s.port < 1 || s.port > 65535) return 'The port is a number from 1 to 65535.';
  if (!s.path.trim().endsWith('/api_jsonrpc.php')) return 'The path ends in /api_jsonrpc.php.';
  if (s.login === '') return 'Choose the read-only API token.';
  return null;
}

export interface SourcesViewProps {
  sources: readonly Source[];
  tokens: readonly { id: string; name: string }[];
  ranges: readonly ReadRange[];
  busy: boolean;
  error: string | null;
  onAdd: (s: NewSource) => void;
  onRemove: (id: string) => void;
}

export function SourcesView({ sources, tokens, ranges, busy, error, onAdd, onRemove }: SourcesViewProps) {
  const [draft, setDraft] = useState<NewSource | null>(null);
  const problem = draft ? sourceProblem(draft, ranges) : null;
  const set = (p: Partial<NewSource>) => setDraft((d) => ({ ...(d ?? EMPTY), ...p }));
  return (
    <section className="org-page" data-testid="device-reading-sources">
      <div className="org-field__label">Monitoring sources</div>
      <p className="org-field__hint">
        A monitor Fathom may read hosts and up or down from. Zabbix 7.0 or later. The reader asks it, at an address inside a range
        above, with a read-only API token from the vault; Fathom itself polls nothing and keeps no status.
      </p>
      {sources.length === 0 && draft === null ? <p className="org-field__hint">No source is listed.</p> : null}
      {sources.length > 0 && (
        <table className="org-table">
          <thead>
            <tr>
              <th>Name</th>
              <th>Address</th>
              <th>Token</th>
              <th>Added</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {sources.map((s) => (
              <tr key={s.id} data-testid="source-row">
                <td>{s.name}</td>
                {s.untrusted ? (
                  <td colSpan={3} className="org-field__hint" data-testid="source-untrusted">
                    This source can’t be trusted: its row was changed outside Fathom, so nothing is sent to it. Remove it, then add it again.
                  </td>
                ) : (
                  <>
                    <td className="org-mono">
                      https://{s.tlsName ?? s.address}
                      {s.port !== 443 ? `:${s.port}` : ''}
                      {s.path}
                    </td>
                    <td>{tokens.find((t) => t.id === s.login)?.name ?? 'a vault login'}</td>
                    <td>{dateTimeLabel(Math.floor(s.addedAt / 1000))}</td>
                  </>
                )}
                <td className="org-table__actions">
                  <button type="button" className="home__btn btn-small" disabled={busy} onClick={() => onRemove(s.id)}>
                    Remove
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {draft === null ? (
        <button type="button" className="home__btn btn-small" disabled={busy} onClick={() => setDraft(EMPTY)} data-testid="add-source">
          Add Zabbix
        </button>
      ) : (
        <div className="source-form" data-testid="source-form">
          <label className="org-field">
            <span className="org-field__label">Name</span>
            <input className="org-input" value={draft.name} placeholder="Zabbix, head office" onChange={(e) => set({ name: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Address</span>
            <input className="org-input org-mono" value={draft.address} placeholder="10.20.0.5" onChange={(e) => set({ address: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Port</span>
            <input className="org-input org-mono" inputMode="numeric" value={String(draft.port)} onChange={(e) => set({ port: Number(e.target.value) || 0 })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Path</span>
            <input className="org-input org-mono" value={draft.path} onChange={(e) => set({ path: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Name on its certificate</span>
            <input className="org-input org-mono" value={draft.tlsName} placeholder="zabbix.example.net (optional)" onChange={(e) => set({ tlsName: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Its certificate authority, PEM</span>
            <textarea className="org-input org-mono" rows={3} value={draft.ca} placeholder="Only when a private authority signed it" onChange={(e) => set({ ca: e.target.value })} />
          </label>
          <label className="org-field">
            <span className="org-field__label">Read-only API token</span>
            <select className="org-input" value={draft.login} onChange={(e) => set({ login: e.target.value })}>
              <option value="">Choose…</option>
              {tokens.map((t) => (
                <option key={t.id} value={t.id}>
                  {t.name}
                </option>
              ))}
            </select>
          </label>
          {tokens.length === 0 ? (
            <p className="org-field__hint">
              Add the token to the vault as an API login, tick &quot;This is a read-only account&quot; and copy it for Fathom. In Zabbix,
              give its user a role whose API access allows only host.get, hostgroup.get and apiinfo.version, and read access to the host
              groups this design needs.
            </p>
          ) : null}
          {problem ? <p className="org-field__hint">{problem}</p> : null}
          <div className="source-form__actions">
            <button type="button" className="home__btn" disabled={busy || problem !== null} onClick={() => onAdd(draft)}>
              Add source
            </button>
            <button type="button" className="home__btn btn-quiet" disabled={busy} onClick={() => setDraft(null)}>
              Cancel
            </button>
          </div>
        </div>
      )}
      {error ? (
        <p className="home__error" role="alert">
          {error}
        </p>
      ) : null}
    </section>
  );
}

export function Sources({ organisationId, ranges }: { organisationId: string; ranges: readonly ReadRange[] }) {
  const vault = useVault(organisationId);
  const tokens = vault.load.status === 'ready' ? tokenLogins(vault.load.value.entries) : [];
  const [sources, setSources] = useState<Source[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const reload = useCallback(() => {
    fetchSources(organisationId).then(setSources, (e: unknown) => setError(describeError(e)));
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
    <SourcesView
      sources={sources}
      tokens={tokens}
      ranges={ranges}
      busy={busy}
      error={error}
      onAdd={(s) => run(addSource(organisationId, s))}
      onRemove={(id) => run(removeSource(organisationId, id))}
    />
  );
}

export interface SweepViewProps {
  ranges: readonly ReadRange[];
  busy: boolean;
  answer: (SweepAnswer & { cidr: string }) | null;
  error: string | null;
  onSweep: (cidr: string) => void;
}

/** The sweep's range must be inside one listed range; checked roughly here by its first address. */
export function sweepRangeProblem(cidr: string, ranges: readonly ReadRange[]): string | null {
  const p = sweepProblem(cidr);
  if (p !== null) return p;
  const base = cidr.trim().split('/')[0]!;
  return ranges.some((r) => inRange(base, r.cidr)) ? null : 'A sweep stays inside a management range above.';
}

export function SweepView({ ranges, busy, answer, error, onSweep }: SweepViewProps) {
  const [cidr, setCidr] = useState('');
  const problem = cidr.trim() === '' ? null : sweepRangeProblem(cidr, ranges);
  return (
    <section className="org-page" data-testid="device-reading-sweep">
      <div className="org-field__label">Sweep a range</div>
      <p className="org-field__hint">
        Asks every address in a /24 or smaller, inside a range above, whether an SNMPv3 agent answers. It sends only SNMPv3&apos;s
        first-contact message, which carries no login, twenty addresses a second. What answers waits on the list above for your
        approval, and shows in each design&apos;s Found list. No port scan, and each sweep is recorded.
      </p>
      <div className="sweep-form">
        <input className="org-input org-mono" value={cidr} placeholder="10.20.5.0/24" aria-label="Range to sweep" onChange={(e) => setCidr(e.target.value)} />
        <button type="button" className="home__btn" disabled={busy || cidr.trim() === '' || problem !== null} onClick={() => onSweep(cidr)} data-testid="sweep">
          {busy ? 'Sweeping…' : 'Sweep'}
        </button>
      </div>
      {problem ? <p className="org-field__hint">{problem}</p> : null}
      {answer ? (
        <p className="org-field__hint" role="status" data-testid="sweep-answer">
          {answer.cidr}: {answer.answered} of {answer.asked} addresses answered
          {answer.fresh > 0 ? `; ${answer.fresh} new, waiting for approval above.` : '; none new.'}
        </p>
      ) : null}
      {error ? (
        <p className="home__error" role="alert">
          {error}
        </p>
      ) : null}
    </section>
  );
}

export function Sweep({ organisationId, ranges, onSwept }: { organisationId: string; ranges: readonly ReadRange[]; onSwept: () => void }) {
  const [busy, setBusy] = useState(false);
  const [answer, setAnswer] = useState<(SweepAnswer & { cidr: string }) | null>(null);
  const [error, setError] = useState<string | null>(null);
  return (
    <SweepView
      ranges={ranges}
      busy={busy}
      answer={answer}
      error={error}
      onSweep={(cidr) => {
        setBusy(true);
        setError(null);
        sweep(organisationId, cidr).then(
          (a) => {
            setAnswer({ ...a, cidr: cidr.trim() });
            setBusy(false);
            onSwept();
          },
          (e: unknown) => {
            setError(describeError(e));
            setBusy(false);
          },
        );
      }}
    />
  );
}
