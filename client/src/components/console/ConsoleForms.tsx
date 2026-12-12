import { useState, type FormEvent, type ReactNode } from 'react';

import {
  createAccountShell,
  createOrganisationShell,
  issueAccountEnrolment,
  setAccountDisabled,
  type AccountRow,
  type Invitation,
  type OperatorRow,
  type OrganisationClaim,
} from '../../api/console';
import { SkeletonRows } from '../ui/Skeleton';
import { describeConsoleError } from './describeConsoleError';
import './console.css';

// The console's forms and small parts, moved out of `Console.tsx` when it became a section list (ADR-0108).

export type Loaded<T> = { status: 'loading' } | { status: 'ready'; value: T } | { status: 'error'; message: string };

/** One thing this board minted in this session, kept so the token stays
 * readable until the operator leaves. Not persisted anywhere: a token in
 * storage is a token in a backup. */
export interface Minted {
  kind: 'account' | 'reissue' | 'organisation';
  label: string;
  invitation: Invitation;
  /** Only present for `kind === 'organisation'`: what
   * `redeemOrganisationClaim` needs. */
  claim?: OrganisationClaim;
}


export function ListBlock<T>({
  loaded,
  empty,
  render,
}: {
  loaded: Loaded<T[]>;
  empty: string;
  render: (rows: T[]) => ReactNode;
}) {
  if (loaded.status === 'loading') return <SkeletonRows rows={3} />;
  if (loaded.status === 'error') return <p className="console__error">{loaded.message}</p>;
  if (loaded.value.length === 0) return <p className="console__muted">{empty}</p>;
  return <>{render(loaded.value)}</>;
}

export function AccountForm({ onMinted, onMade }: { onMinted: (m: Minted) => void; onMade: () => void }) {
  const [address, setAddress] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const invitation = await createAccountShell(address.trim(), displayName.trim());
      onMinted({ kind: 'account', label: `Invitation for ${address.trim()} (${displayName.trim()})`, invitation });
      onMade();
      setAddress('');
      setDisplayName('');
    } catch (e) {
      setError(describe(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="console__form" onSubmit={submit}>
      <div className="console__form-title">New account</div>
      <label className="console__label" htmlFor="console-account-address">
        Address
      </label>
      <input
        id="console-account-address"
        className="console__input"
        type="text"
        autoComplete="off"
        value={address}
        onChange={(e) => setAddress(e.target.value)}
        disabled={busy}
        required
      />
      <label className="console__label" htmlFor="console-account-name">
        Display name
      </label>
      <input
        id="console-account-name"
        className="console__input"
        type="text"
        autoComplete="off"
        value={displayName}
        onChange={(e) => setDisplayName(e.target.value)}
        disabled={busy}
        required
      />
      <button
        type="submit"
        className="btn btn-main"
        disabled={busy || address.trim().length < 3 || displayName.trim().length === 0}
      >
        {busy ? 'Creating…' : 'Create the account and its invitation'}
      </button>
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </form>
  );
}

/** The signed-in server admin by name and address, from the register; the id only while the register loads or if
 * this id is not in it. */
export function SignedInAs({ operatorId, operators }: { operatorId: string; operators: Loaded<OperatorRow[]> }) {
  const me = operators.status === 'ready' ? operators.value.find((row) => row.id === operatorId) : undefined;
  // The id stays on the element for the browser drives; a person reads the name.
  if (me === undefined) {
    return (
      <code className="console__id" data-operator-id={operatorId}>
        {operatorId}
      </code>
    );
  }
  return (
    <span className="console__id console__id--named" data-operator-id={operatorId} title={operatorId}>
      <strong>{me.displayName}</strong>
      {me.address !== null && me.address !== me.displayName && <> ({me.address})</>}
    </span>
  );
}

/** How an account reads in a picker: its name, then its address when that says something more. */
export function accountLabel(row: AccountRow): string {
  const who = row.address !== '' && row.address !== row.displayName ? `${row.displayName} · ${row.address}` : row.displayName || row.address;
  return row.disabled ? `${who} (turned off)` : who;
}

/** UI review r1: a picker of the server's accounts, by name, in place of a typed account id. */
function AccountPicker({
  id,
  accounts,
  value,
  onChange,
  disabled,
}: {
  id: string;
  accounts: Loaded<AccountRow[]>;
  value: string;
  onChange: (accountId: string) => void;
  disabled: boolean;
}) {
  if (accounts.status === 'loading') return <SkeletonRows rows={1} />;
  if (accounts.status === 'error') return <p className="console__error">{accounts.message}</p>;
  const rows = [...accounts.value].sort((a, b) => accountLabel(a).localeCompare(accountLabel(b)));
  return (
    <select id={id} className="console__select" value={value} onChange={(e) => onChange(e.target.value)} disabled={disabled || rows.length === 0}>
      <option value="">{rows.length === 0 ? 'No accounts yet' : 'Choose an account…'}</option>
      {rows.map((row) => (
        <option key={row.id} value={row.id}>
          {accountLabel(row)}
        </option>
      ))}
    </select>
  );
}

export function ReissueForm({ accounts, onMinted }: { accounts: Loaded<AccountRow[]>; onMinted: (m: Minted) => void }) {
  const [accountId, setAccountId] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const chosen = accounts.status === 'ready' ? accounts.value.find((row) => row.id === accountId) : undefined;

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (chosen === undefined) return;
    setBusy(true);
    setError(null);
    try {
      const invitation = await issueAccountEnrolment(chosen.id);
      onMinted({ kind: 'reissue', label: `New invitation for ${accountLabel(chosen)}`, invitation });
      setAccountId('');
    } catch (e) {
      setError(describe(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="console__form" onSubmit={submit}>
      <div className="console__form-title">Make a new invitation</div>
      <p className="console__note">
        Use this when someone lost their invitation, it ran out, or they need to set up sign-in again. It is made
        out to the email already on the account; you cannot choose another.
      </p>
      <label className="console__label" htmlFor="console-reissue-id">
        Account
      </label>
      <AccountPicker id="console-reissue-id" accounts={accounts} value={accountId} onChange={setAccountId} disabled={busy} />
      <button type="submit" className="btn btn-main" disabled={busy || chosen === undefined}>
        {busy ? 'Making…' : 'Make'}
      </button>
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </form>
  );
}

export function DisableForm({ accounts, onChanged }: { accounts: Loaded<AccountRow[]>; onChanged: () => void }) {
  const [accountId, setAccountId] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const chosen = accounts.status === 'ready' ? accounts.value.find((row) => row.id === accountId) : undefined;

  async function act(disabled: boolean) {
    if (chosen === undefined) return;
    setBusy(true);
    setError(null);
    setDone(null);
    try {
      await setAccountDisabled(chosen.id, disabled);
      setDone(`${chosen.displayName || chosen.address} is turned ${disabled ? 'off' : 'on'}.`);
      onChanged();
    } catch (e) {
      setError(describe(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="console__form" onSubmit={(e) => e.preventDefault()}>
      <div className="console__form-title">Turn an account off or on</div>
      <p className="console__note">
        Turning an account off stops sign-in straight away. It does not remove what the person can do inside an
        organisation. A Steward of that organisation does that.
      </p>
      <label className="console__label" htmlFor="console-disable-id">
        Account
      </label>
      <AccountPicker
        id="console-disable-id"
        accounts={accounts}
        value={accountId}
        onChange={(id) => {
          setAccountId(id);
          setDone(null);
        }}
        disabled={busy}
      />
      <div className="console__row">
        <button
          type="button"
          className="btn btn-main"
          disabled={busy || chosen === undefined || chosen.disabled}
          onClick={() => act(true)}
        >
          Turn off
        </button>
        <button
          type="button"
          className="btn"
          disabled={busy || chosen === undefined || !chosen.disabled}
          onClick={() => act(false)}
        >
          Turn on
        </button>
      </div>
      {done && <p className="console__muted">{done}</p>}
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </form>
  );
}

export function OrganisationForm({ onMinted }: { onMinted: (m: Minted) => void }) {
  const [displayName, setDisplayName] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const claim = await createOrganisationShell(displayName.trim());
      onMinted({
        kind: 'organisation',
        label: `Setup link for the new organisation "${displayName.trim()}"`,
        invitation: claim,
        claim,
      });
      setDisplayName('');
    } catch (e) {
      setError(describe(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="console__form" onSubmit={submit}>
      <div className="console__form-title">New organisation</div>
      <label className="console__label" htmlFor="console-org-name">
        Display name
      </label>
      <input
        id="console-org-name"
        className="console__input"
        type="text"
        autoComplete="off"
        value={displayName}
        onChange={(e) => setDisplayName(e.target.value)}
        disabled={busy}
        required
      />
      <button type="submit" className="btn btn-main" disabled={busy || displayName.trim().length === 0}>
        {busy ? 'Creating…' : 'Create the organisation and its setup link'}
      </button>
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </form>
  );
}

/** The server's own wording where it gave one, in one place now that four
 * components need it: `./describeConsoleError.ts`. */
function describe(error: unknown): string {
  return describeConsoleError(error);
}

export function formatUnix(unixSeconds: number): string {
  return new Date(unixSeconds * 1000).toLocaleString();
}
