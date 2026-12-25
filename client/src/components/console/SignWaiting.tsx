import { useState, type ReactNode } from 'react';

import {
  signOperatorRequest,
  signSettingChange,
  type ConsolePending,
  type PendingSetting,
} from '../../api/adminConsole';
import { describeConsoleError } from './describeConsoleError';
import './adminPages.css';

/**
 * "Waiting for your signature" (ADR-0108): each operator request and settings change another admin asked for that
 * this admin may sign, with what they would be agreeing to and a tick that says they expected it. Shown at the top of
 * Health and of Accounts. The signature is made by this browser's operator key over the bytes `operators.rs`
 * defines; the server re-checks the seconder rule whatever this page shows.
 */
export interface SignWaitingProps {
  actingOperatorId: string;
  pending: ConsolePending;
  /** Operator id to display name, for "asked by". */
  names: ReadonlyMap<string, string>;
  onChanged: () => void;
}

export function signable(pending: ConsolePending): number {
  return pending.operators.filter((r) => r.youMaySign).length + pending.settings.filter((s) => s.youMaySign).length;
}

export function SignWaiting({ actingOperatorId, pending, names, onChanged }: SignWaitingProps) {
  const requests = pending.operators.filter((r) => r.youMaySign);
  const settings = pending.settings.filter((s) => s.youMaySign);
  if (requests.length === 0 && settings.length === 0) return null;
  const name = (id: string) => names.get(id) ?? id;
  return (
    <>
      {requests.map((r) => (
        <SignCard
          key={r.id}
          what={
            <>
              Make <strong>{r.displayName}</strong> a server admin
            </>
          }
          facts={[
            ['Email', r.address],
            ['Asked by', `${name(r.requestedBy)}, ${when(r.requestedAtUnix)}`],
            ['Takes effect', `once you sign, from ${when(r.effectiveAtUnix)}`],
          ]}
          note={`A server admin can see every account, make organisations, and change Mail and backups. Only sign if you know ${r.displayName} and expected this.`}
          tick={`I know ${r.displayName} and expected this request.`}
          sign={() => signOperatorRequest(actingOperatorId, r)}
          onSigned={onChanged}
          testId={`sign-operator-${r.id}`}
        />
      ))}
      {settings.map((s) => (
        <SignCard
          key={s.id}
          what={<>Change {settingWords(s)}</>}
          facts={[
            ...(s.summary ? ([['New value', s.summary]] as [string, string][]) : []),
            ['Asked by', name(s.requestedBy)],
            ['Takes effect', `once you sign, from ${when(s.effectiveAtUnix)}`],
          ]}
          note="Your signature goes into the save history beside theirs."
          tick="I expected this change."
          sign={() => signSettingChange(actingOperatorId, s)}
          onSigned={onChanged}
          testId={`sign-setting-${s.id}`}
        />
      ))}
    </>
  );
}

export function settingWords(s: Pick<PendingSetting, 'key'>): string {
  if (s.key === 'smtp') return 'the mail settings';
  if (s.key === 'security_signals') return 'which security signals are on';
  if (s.key === 'ai') return 'the settings of Fathom’s own AI';
  return `the setting ${s.key}`;
}

function when(unix: number): string {
  return new Date(unix * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

function SignCard({
  what,
  facts,
  note,
  tick,
  sign,
  onSigned,
  testId,
}: {
  what: ReactNode;
  facts: [string, string][];
  note: string;
  tick: string;
  sign: () => Promise<void>;
  onSigned: () => void;
  testId: string;
}) {
  const [expected, setExpected] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [later, setLater] = useState(false);
  if (later) return null;
  const go = async () => {
    setBusy(true);
    setError(null);
    try {
      await sign();
      onSigned();
    } catch (e) {
      setError(describeConsoleError(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="sign-card" data-testid={testId} aria-label="Waiting for your signature">
      <div className="sign-card__head">Waiting for your signature</div>
      <div className="sign-card__what">{what}</div>
      <table className="sign-card__facts">
        <tbody>
          {facts.map(([k, v]) => (
            <tr key={k}>
              <td>{k}</td>
              <td>{v}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <p className="sign-card__meta">{note}</p>
      <label className="sign-card__row">
        <input type="checkbox" checked={expected} onChange={(e) => setExpected(e.target.checked)} disabled={busy} />
        {tick}
      </label>
      <div className="sign-card__row">
        <button type="button" className="btn btn-main" disabled={!expected || busy} onClick={() => void go()}>
          {busy ? 'Signing…' : 'Sign'}
        </button>
        <button type="button" className="btn" disabled={busy} onClick={() => setLater(true)}>
          Not now
        </button>
      </div>
      {error && (
        <p className="console__error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

