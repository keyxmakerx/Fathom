import { useState, type FormEvent } from 'react';

import {
  disableOperator,
  requestOperator,
  type OperatorRow,
  type PendingChange,
} from '../../api/console';
import { cancelOperatorRequest, handOverSetupCode, type ConsolePending, type WaitingSeat } from '../../api/adminConsole';
import { formatToken } from '../../api/enrolment';
import { downloadBytes } from '../../print/download';
import { KeySaveActions } from '../ui/KeySave';
import { describeConsoleError } from './describeConsoleError';
import { setupAddress } from './invitationAddress';
import './adminPages.css';
import '../../styles/console.css';

/**
 * The operator register and the two verbs on it -- ADR-0055 decisions 3, 4
 * and 5.
 *
 * **A colleague is invited at an address**, not only under a display name:
 * decision 5's handoff is "add the successor, they sign in on their own",
 * and an operator with no address of record has nowhere to be told anything.
 * The address is inside the assertion the requesting operator signs, so the
 * operator signs where the invitation goes.
 *
 * With one live operator the quorum is `min(2, live)` = 1: the request
 * stands alone and waits out the 24-hour delay. That is not a weaker rule
 * than §3.5's for stewards; it is the same rule, finally ported.
 */
export interface OperatorsProps {
  actingOperatorId: string;
  rows: OperatorRow[];
  /** What is still open (ADR-0108): requests that have not applied, and seats waiting for their setup code. */
  pending: ConsolePending | null;
  names: ReadonlyMap<string, string>;
  /** `window.location.origin`, for the setup address beside a handed-over code. */
  origin: string;
  onChanged: () => void;
}

export function Operators({ actingOperatorId, rows, pending, names, origin, onChanged }: OperatorsProps) {
  const name = (id: string) => names.get(id) ?? id;
  const seats = new Map((pending?.seats ?? []).map((s) => [s.operator, s]));
  const requests = pending?.operators ?? [];
  return (
    <>
      <table className="console__table" data-testid="operators-table">
        <thead>
          <tr>
            <th>Name</th>
            <th>Email</th>
            <th>Added by</th>
            <th>Status</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => {
            const seat = seats.get(row.id);
            return (
              <tr key={row.id} className={row.disabled ? 'console__row--disabled' : undefined}>
                <td>
                  {row.displayName}
                  {row.id === actingOperatorId && <span className="console__muted"> · you</span>}
                </td>
                <td>{row.address ?? <span className="console__muted">no email on file</span>}</td>
                <td>{row.createdBy ? name(row.createdBy) : 'first start'}</td>
                <td>
                  {row.disabled
                    ? 'removed'
                    : seat
                      ? 'waiting for their setup code'
                      : row.neverIndependentlySignedIn
                        ? 'not signed in yet'
                        : 'active'}
                </td>
                <td>
                  {!row.disabled && row.id !== actingOperatorId && <DisableButton operatorId={row.id} onChanged={onChanged} />}
                </td>
              </tr>
            );
          })}
          {requests.map((r) => (
            <tr key={r.id} data-testid={`operator-request-${r.id}`}>
              <td>{r.displayName}</td>
              <td>{r.address}</td>
              <td>{name(r.requestedBy)}</td>
              <td>
                {r.needsSecond && r.secondedBy === null
                  ? 'asked for, waiting for a second admin to sign'
                  : `asked for, takes effect ${new Date(r.effectiveAtUnix * 1000).toLocaleString()}`}
              </td>
              <td>
                <CancelRequest id={r.id} onChanged={onChanged} />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {(pending?.seats ?? [])
        .filter((s) => s.youMayHandOver)
        .map((s) => (
          <SetupCodeHandover key={s.operator} seat={s} origin={origin} onDone={onChanged} />
        ))}
      <AddColleague actingOperatorId={actingOperatorId} onChanged={onChanged} />
    </>
  );
}

function CancelRequest({ id, onChanged }: { id: string; onChanged: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const act = async () => {
    setBusy(true);
    setError(null);
    try {
      await cancelOperatorRequest(id);
      onChanged();
    } catch (e) {
      setError(describeConsoleError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <button type="button" className="btn" disabled={busy} onClick={() => void act()}>
        {busy ? 'Cancelling…' : 'Cancel request'}
      </button>
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </>
  );
}

/**
 * A new admin's setup code, shown once to the admin who asked for them (Sign-offs, admin rework choice 1 A; ADR-0055
 * decision 7 keeps it out of mail). Making a new one ends the one before it.
 */
function SetupCodeHandover({ seat, origin, onDone }: { seat: WaitingSeat; origin: string; onDone: () => void }) {
  const [code, setCode] = useState<{ token: string; expiresAtUnix: number } | null>(null);
  const [given, setGiven] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const make = async () => {
    setBusy(true);
    setError(null);
    setGiven(false);
    try {
      const invitation = await handOverSetupCode(seat.operator);
      setCode({ token: formatToken(invitation.token, 'operator'), expiresAtUnix: invitation.expiresAtUnix });
    } catch (e) {
      setError(describeConsoleError(e));
    } finally {
      setBusy(false);
    }
  };
  const address = code ? setupAddress(origin, code.token) : '';
  const text = code
    ? `Fathom setup code for ${seat.displayName} (${seat.address})\n\n${code.token}\n\nOpen ${address}\nIt works once and runs out ${new Date(code.expiresAtUnix * 1000).toLocaleString()}.\n`
    : '';
  return (
    <section className="handover" data-testid={`setup-code-${seat.operator}`} aria-label={`Setup code for ${seat.displayName}`}>
      <div className="console__form-title">{seat.displayName}'s setup code</div>
      {code === null ? (
        <>
          <p className="console__note">
            {seat.displayName} is a server admin now and needs a setup code to set their password. You give it to them
            yourself: Fathom shows it once, here, and never emails it.
          </p>
          <div className="sign-card__row">
            <button type="button" className="btn btn-main" disabled={busy} onClick={() => void make()}>
              {busy ? 'Making…' : 'Make the setup code'}
            </button>
          </div>
        </>
      ) : (
        <>
          <code className="handover__token" data-testid="setup-code">
            {code.token}
          </code>
          <div className="handover__addr">{address}</div>
          <p className="console__note">
            Shown once. It works once, only for {seat.address}, and runs out{' '}
            {new Date(code.expiresAtUnix * 1000).toLocaleString()}. Hand it over the way you would a door key: in
            person, or by a call where they can hear it is you.
          </p>
          <KeySaveActions
            copyText={code.token}
            onDownload={() => downloadBytes(`fathom-setup-code-${seat.displayName.replace(/[^A-Za-z0-9]+/g, '-')}.txt`, text, 'text/plain')}
            onPrint={() => window.print()}
          />
          <label className="sign-card__row">
            <input type="checkbox" checked={given} onChange={(e) => setGiven(e.target.checked)} />I have given {seat.displayName} the code.
          </label>
          <div className="sign-card__row">
            <button type="button" className="btn btn-main" disabled={!given} onClick={onDone}>
              Done
            </button>
            <button type="button" className="btn" disabled={busy} onClick={() => void make()}>
              New setup code
            </button>
          </div>
        </>
      )}
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

function DisableButton({ operatorId, onChanged }: { operatorId: string; onChanged: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);

  async function act() {
    setBusy(true);
    setError(null);
    try {
      await disableOperator(operatorId);
      setConfirming(false);
      onChanged();
    } catch (e) {
      setError(describeConsoleError(e));
    } finally {
      setBusy(false);
    }
  }

  if (!confirming) {
    return (
      <button type="button" className="btn" onClick={() => setConfirming(true)}>
        Disable
      </button>
    );
  }
  return (
    <>
      <button type="button" className="btn btn-danger" disabled={busy} onClick={act}>
        {busy ? 'Disabling…' : 'Disable, and there is no re-enable'}
      </button>
      <button
        type="button"
        className="btn"
        disabled={busy}
        onClick={() => setConfirming(false)}
      >
        Keep
      </button>
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </>
  );
}

function AddColleague({
  actingOperatorId,
  onChanged,
}: {
  actingOperatorId: string;
  onChanged: () => void;
}) {
  const [displayName, setDisplayName] = useState('');
  const [address, setAddress] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<PendingChange | null>(null);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      setPending(await requestOperator(actingOperatorId, displayName.trim(), address.trim()));
      setDisplayName('');
      setAddress('');
      onChanged();
    } catch (e) {
      setError(describeConsoleError(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="console__form" onSubmit={submit}>
      <div className="console__form-title">Add a server admin</div>
      <p className="console__note">
        Fathom wants two server admins, so that one person being away does not lock everyone out. Your request is
        signed in this browser and written to the history. With a second admin it waits for their signature; alone,
        it waits out a delay. Then this page shows you a setup code to hand your colleague. Fathom never emails it.
      </p>
      <label className="console__label" htmlFor="console-operator-name">
        Display name
      </label>
      <input
        id="console-operator-name"
        className="console__input"
        type="text"
        autoComplete="off"
        value={displayName}
        onChange={(e) => setDisplayName(e.target.value)}
        disabled={busy}
        required
      />
      <label className="console__label" htmlFor="console-operator-address">
        Address
      </label>
      <input
        id="console-operator-address"
        className="console__input"
        type="text"
        autoComplete="off"
        value={address}
        onChange={(e) => setAddress(e.target.value)}
        disabled={busy}
        required
      />
      <button
        type="submit"
        className="btn btn-main"
        disabled={busy || displayName.trim().length === 0 || address.trim().length < 3}
      >
        {busy ? 'Requesting…' : 'Ask for this server admin'}
      </button>
      {pending && (
        <p className="console__muted">
          Requested. Change <code>{pending.id}</code> applies at{' '}
          {new Date(pending.effectiveAtUnix * 1000).toLocaleString()}. Until then it is listed above, where it can be
          cancelled.
        </p>
      )}
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </form>
  );
}
