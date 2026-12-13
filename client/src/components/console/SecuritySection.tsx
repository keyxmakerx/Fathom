import { useState } from 'react';

import { cancelSettingChange, type ConsolePending } from '../../api/adminConsole';
import { decideFlag, requestSignals, SIGNALS, type SecurityAnswer, type SecurityFlag, type Signal } from '../../api/adminHealth';
import { PageHeader } from '../ui/PageHeader';
import { SkeletonRows } from '../ui/Skeleton';
import { describeConsoleError } from './describeConsoleError';
import './adminPages.css';

/**
 * Admin › Security (ADR-0108): four signals read from the save history, each switchable, and what they flag. An admin
 * answers a flag ("Looks fine", "Looked into it") and the answer is sealed beside it. Switching a signal off is a
 * settings change a second admin signs, since turning an alarm off is what someone in the wrong seat would do.
 */

export const SIGNAL_WORDS: Record<Signal, { name: string; line: string }> = {
  failed_signins: { name: 'Many failed sign-ins', line: 'Ten or more refused sign-ins in one hour, to any account.' },
  new_address: { name: 'Admin from a new address', line: 'A server admin signs in from an address they have not used before.' },
  unusual_hours: { name: 'Unusual hours', line: 'A server admin signs in more than an hour away from every hour they usually do.' },
  new_admin: { name: 'A new server admin', line: 'Someone became a server admin.' },
};

function at(unix: number): string {
  return new Date(unix * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

/** What a flag says, in words. Pure, so it is tested without a server. */
export function flagWords(f: SecurityFlag, names: ReadonlyMap<string, string>): { what: string; meta: string } {
  const who = f.name || names.get(f.account) || f.account || 'Someone';
  const from = f.from ? ` · from ${f.from}` : '';
  switch (f.signal) {
    case 'failed_signins': {
      const end = new Date((f.atUnix + 3600) * 1000).toLocaleTimeString(undefined, { timeStyle: 'short' });
      return { what: `${f.count} failed sign-ins in one hour`, meta: `${at(f.atUnix)} to ${end}` };
    }
    case 'new_address':
      return { what: `${who} signed in to Admin from a new address`, meta: `${at(f.atUnix)}${from}` };
    case 'unusual_hours':
      return { what: `${who} signed in to Admin at an unusual hour`, meta: `${at(f.atUnix)}${from}` };
    case 'new_admin':
      return { what: `${who} became a server admin`, meta: at(f.atUnix) };
  }
}

const DECISION_WORDS: Record<string, string> = { looks_fine: 'Looks fine', looked_into: 'Looked into it' };

export interface SecuritySectionProps {
  actingOperatorId: string;
  security: { status: 'loading' } | { status: 'error'; message: string } | { status: 'ready'; value: SecurityAnswer };
  pending: ConsolePending | null;
  names: ReadonlyMap<string, string>;
  onChanged: () => void;
}

export function SecuritySection({ actingOperatorId, security, pending, names, onChanged }: SecuritySectionProps) {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const run = async (key: string, act: () => Promise<unknown>) => {
    setBusy(key);
    setError(null);
    try {
      await act();
      onChanged();
    } catch (e) {
      setError(describeConsoleError(e));
    } finally {
      setBusy(null);
    }
  };
  const waiting = pending?.settings.find((s) => s.key === 'security_signals') ?? null;

  return (
    <section className="console__section" aria-label="Security" data-testid="console-security">
      <PageHeader
        title="Security"
        lede="Signals Fathom reads from the save history, and what they found this week."
        tip="Each flag is an entry or a pattern in the save history. Answering it records who looked and when; it changes nothing else."
      />
      {security.status === 'loading' && <SkeletonRows label="Reading the save history…" rows={3} />}
      {security.status === 'error' && <p className="console__error">Security could not be read: {security.message}</p>}
      {security.status === 'ready' && (
        <>
          {(() => {
            const open = security.value.flags.filter((f) => f.decided === null);
            const answered = security.value.flags.filter((f) => f.decided !== null);
            return (
              <>
                <div className="sec-h">To look at</div>
                {open.length === 0 && <p className="console__note">Nothing this week.</p>}
                {open.map((f) => {
                  const w = flagWords(f, names);
                  return (
                    <div key={f.id} className="flag" data-testid={`flag-${f.id}`}>
                      <div>
                        <div className="flag__what">{w.what}</div>
                        <div className="flag__meta">{w.meta}</div>
                      </div>
                      {f.account === actingOperatorId ? (
                        <div className="flag__meta">About you: another admin answers it.</div>
                      ) : (
                      <div className="sign-card__row">
                        <button type="button" className="btn btn-small" disabled={busy !== null} onClick={() => void run(f.id, () => decideFlag(f, 'looks_fine'))}>
                          Looks fine
                        </button>
                        <button type="button" className="btn btn-small" disabled={busy !== null} onClick={() => void run(f.id, () => decideFlag(f, 'looked_into'))}>
                          Looked into it
                        </button>
                      </div>
                      )}
                    </div>
                  );
                })}
                {answered.length > 0 && <div className="sec-h">Answered</div>}
                {answered.map((f) => {
                  const w = flagWords(f, names);
                  const d = f.decided!;
                  return (
                    <div key={f.id} className="flag flag--done">
                      <div>
                        <div className="flag__what">{w.what}</div>
                        <div className="flag__meta">
                          {w.meta} · {DECISION_WORDS[d.decision] ?? d.decision}, {names.get(d.by) ?? d.by}, {at(d.atUnix)}
                        </div>
                      </div>
                    </div>
                  );
                })}
              </>
            );
          })()}

          <div className="sec-h">Signals</div>
          {waiting && (
            <div className="flag">
              <div>
                <div className="flag__what">A change to the signals is waiting</div>
                <div className="flag__meta">
                  {waiting.summary || 'Which signals are on'} · asked by {names.get(waiting.requestedBy) ?? waiting.requestedBy}
                  {waiting.needsSecond && waiting.secondedBy === null ? ' · waits for a second admin to sign' : ` · takes effect ${at(waiting.effectiveAtUnix)}`}
                </div>
              </div>
              <button type="button" className="btn btn-small" disabled={busy !== null} onClick={() => void run('cancel', () => cancelSettingChange(waiting.id))}>
                Cancel
              </button>
            </div>
          )}
          <div className="sig-list">
            {SIGNALS.map((key) => {
              const on = security.value.signals.find((s) => s.key === key)?.on ?? true;
              const next = SIGNALS.filter((s) => (s === key ? !on : (security.value.signals.find((x) => x.key === s)?.on ?? true)));
              return (
                <div key={key} className="sig" data-testid={`signal-${key}`}>
                  <div>
                    <div className="sig__name">{SIGNAL_WORDS[key].name}</div>
                    <div className="sig__line">{SIGNAL_WORDS[key].line}</div>
                  </div>
                  <button
                    type="button"
                    className="btn btn-small"
                    disabled={busy !== null || waiting !== null}
                    title={waiting ? 'A change to the signals is already waiting' : undefined}
                    onClick={() => void run(key, () => requestSignals(actingOperatorId, next))}
                  >
                    {on ? 'On · turn off' : 'Off · turn on'}
                  </button>
                </div>
              );
            })}
          </div>
          <p className="console__note">Reads the newest {security.value.scanned.toLocaleString()} entries of the save history. Hours are compared in UTC.</p>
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
