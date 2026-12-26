// What was on a slip, corrected from its purchase's page: the receiving page's counts and serials.
// What is typed is kept in the tab's memory, and is moved onto the slip as it is whenever the
// purchase changes, so no refusal costs any of it.

import { useCallback, useEffect, useState, type FormEvent } from 'react';

import { correctUnits, fetchPurchase, fetchSlipUnits, hasMoved, type Purchase, type ReceiverLine, type Slip, type SlipContents } from '../../api/purchases';
import { SerialBox } from './Boxes';
import { buildCorrection, changesNothing, heldWords, rebaseUnits, talliesOf, type Tallies } from './correction';
import { refusalWords, Words } from './problems';
import { boxes, newTally, type Tally } from './receiving';
import type { SlipActs } from './Slips';
import { answerLost } from './slipSend';

export interface KeptUnits {
  /** The purchase's version the slip was last read at: what a save names. */
  version: number;
  was: Tallies;
  lines: Tallies;
}

export const unitsKey = (purchase: string, slip: string): string => `units:${purchase}:${slip}`;

const lineName = (l: ReceiverLine) => (l.number !== '' ? `line ${l.number}` : l.part || l.model || l.description);

export function CorrectUnits({ purchase: p, slip, acts, why, onDone }: { purchase: Purchase; slip: Slip; acts: SlipActs; /** Why this person or slip takes no change at all. */ why: string | null; onDone: () => void }) {
  const { organisation, memory, onAnswered } = acts;
  const key = unitsKey(p.id, slip.id);
  const [held, setHeld] = useState<SlipContents | null>(null);
  const [kept, setKept] = useState<KeptUnits | null>(() => (memory.drafts.get(key) as KeptUnits | undefined) ?? null);
  const [both, setBoth] = useState<string[]>([]);
  const [words, setWords] = useState<string | null>(null);
  const [problems, setProblems] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [turn, setTurn] = useState(0);

  const keep = useCallback(
    (next: KeptUnits) => {
      memory.drafts.set(key, next);
      setKept(next);
    },
    [memory, key],
  );

  useEffect(() => {
    let cancelled = false;
    fetchSlipUnits(organisation, p.id, slip.id).then(
      (contents) => {
        if (cancelled) return;
        const now = talliesOf(contents);
        const before = memory.drafts.get(key) as KeptUnits | undefined;
        const moved = before ? rebaseUnits(before.lines, before.was, now) : { lines: now, both: [] };
        setHeld(contents);
        setBoth((b) => [...new Set([...b, ...moved.both])]);
        keep({ version: p.version, was: now, lines: moved.lines });
      },
      (e: unknown) => !cancelled && setWords(refusalWords(e)),
    );
    return () => {
      cancelled = true;
    };
  }, [organisation, p.id, p.version, slip.id, key, memory, keep, turn]);

  function done() {
    memory.drafts.delete(key);
    onDone();
  }

  const again = (
    <button
      type="button"
      className="btn"
      onClick={() => {
        setWords(null);
        setTurn((n) => n + 1);
      }}
    >
      Load the slip again
    </button>
  );

  if (held === null || kept === null) {
    return (
      <div className="org-box receive-units" data-testid="slip-units">
        <Words text={why ?? words} />
        {why === null && words === null && <p className="home__muted">Loading…</p>}
        <div className="org-actions">
          {why === null && words !== null && again}
          <button type="button" className="btn" onClick={done}>
            Cancel
          </button>
        </div>
      </div>
    );
  }

  const stopped = why ?? heldWords(held.units);
  const typed = kept.lines;
  const shown = p.lines.filter((l) => typed[l.id] !== undefined);
  const others = p.lines.filter((l) => typed[l.id] === undefined);
  const correction = buildCorrection(typed, held, p.lines);
  const stale = kept.version !== p.version;

  const setLine = (line: string, patch: Partial<Tally>) => {
    setProblems([]);
    keep({ ...kept, lines: { ...typed, [line]: { ...(typed[line] ?? newTally()), ...patch } } });
  };

  async function save(e: FormEvent) {
    e.preventDefault();
    setWords(null);
    setProblems(correction.problems);
    if (correction.problems.length > 0) return;
    if (changesNothing(correction, held!)) return setWords('Nothing has been changed.');
    setBusy(true);
    try {
      const answer = await correctUnits(organisation, p.id, slip.id, kept!.version, correction.units, correction.backorders);
      done();
      onAnswered(answer);
      return;
    } catch (error) {
      if (hasMoved(error)) {
        setWords('Someone else changed this purchase, so nothing was saved. It is loaded again and what you typed is still here; save it if it is still right.');
        await fetchPurchase(organisation, p.id).then(onAnswered, (x: unknown) => setWords(refusalWords(x)));
      } else if (answerLost(error)) {
        setWords('No answer arrived, so we do not know whether it was saved. What you typed is still here; save it again.');
      } else {
        setWords(refusalWords(error));
        // What stopped it may be new since the slip was read.
        setTurn((n) => n + 1);
      }
    }
    setBusy(false);
  }

  const total = correction.units.length;
  const summary = [
    `The slip would hold ${total} ${total === 1 ? 'item' : 'items'}; it holds ${held.units.length} now.`,
    correction.added > 0 ? `${correction.added} added.` : '',
    correction.removed > 0 ? `${correction.removed} taken off.` : '',
    correction.altered > 0 ? `${correction.altered} with another serial or line.` : '',
  ]
    .filter(Boolean)
    .join(' ');

  return (
    <form className="org-box receive-units" data-testid="slip-units" noValidate onSubmit={(e) => e.preventDefault()}>
      <strong>What was on this slip</strong>
      {stopped !== null && (
        <p className="org-note receive-units__why" role="alert">
          {stopped}
        </p>
      )}
      {both.length > 0 && (
        <p className="org-note receive-units__why" role="alert" data-testid="units-both">
          {both
            .map((id) => {
              const line = p.lines.find((l) => l.id === id);
              const now = kept.was[id];
              const serials = now?.serials.split('\n').filter(Boolean) ?? [];
              const toCome = now?.toCome ? `, with ${now.toCome} to come` : '';
              return `Someone else changed ${line ? lineName(line) : 'a line'} on this slip too. It now holds ${now ? boxes(now).count : 0}${serials.length > 0 ? `: ${serials.join(', ')}` : ''}${toCome}.`;
            })
            .join(' ')}{' '}
          Saving replaces theirs with what is shown here.
        </p>
      )}
      {shown.map((l) => {
        const t = typed[l.id]!;
        const [what] = [l.part, l.model, l.description].filter((x) => x !== '');
        return (
          <fieldset key={l.id} className="receive-units__line" aria-label={`On ${lineName(l)}`} disabled={busy || why !== null}>
            <div className="receive-units__head">
              <div>
                <strong>{what}</strong>
                <div className="org-sub">
                  {l.number !== '' ? `Line ${l.number} · ` : ''}
                  {l.quantity === null ? 'Not on the order' : `${l.quantity} ordered`}
                </div>
              </div>
              <label className="receive-units__count">
                <span className="org-field__label">On this slip</span>
                <input className="org-input receive__count" type="text" inputMode="numeric" maxLength={4} aria-label={`On this slip, ${lineName(l)}`} placeholder={String(boxes(t).count ?? 0)} value={t.count} onChange={(e) => setLine(l.id, { count: e.target.value })} />
              </label>
            </div>
            <SerialBox tally={t} name={lineName(l)} onChange={(patch) => setLine(l.id, patch)} />
          </fieldset>
        );
      })}
      {others.length > 0 && why === null && (
        <label className="org-field receive-units__add">
          <span className="org-field__label">Add another line of this purchase to the slip</span>
          <select className="org-input" value="" disabled={busy} onChange={(e) => e.target.value !== '' && setLine(e.target.value, {})}>
            <option value="">Choose a line</option>
            {others.map((l) => (
              <option key={l.id} value={l.id}>
                {[l.number, l.part || l.model || l.description].filter(Boolean).join(' · ')}
              </option>
            ))}
          </select>
        </label>
      )}
      {stopped === null && correction.problems.length === 0 && (
        <p className="org-note" data-testid="units-summary">
          {summary}
        </p>
      )}
      {problems.length > 0 && (
        <ul className="receive__problems" role="alert">
          {problems.map((x) => (
            <li key={x}>{x}</li>
          ))}
        </ul>
      )}
      <Words text={words} />
      <div className="org-actions">
        <button type="button" className="btn btn-main" disabled={busy || stale || stopped !== null} onClick={(e) => void save(e)}>
          {busy ? 'Saving…' : 'Save what was on it'}
        </button>
        {stale && words !== null && !busy && again}
        <button type="button" className="btn" onClick={done}>
          Cancel
        </button>
      </div>
    </form>
  );
}
