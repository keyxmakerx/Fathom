// The items on a slip and where each is (ADR-0111 decisions 7.1 and 7.6): Waiting, In Unsorted,
// Placed, or No longer in the design. A design is named, and linked, only for someone who can
// open it, which is the server's answer: it names none to anyone else. From here items are put
// into a design, an offer is taken back, and a unit is put back to waiting.

import { useEffect, useState, type FormEvent } from 'react';

import { fetchUnit, putUnitBack, refusalSentence, takeBackUnit } from '../../api/placing';
import { fetchSlipUnits, mayEdit, mayReceive, type Level, type Purchase, type Slip, type SlipUnit, type UnitState } from '../../api/purchases';
import { heldWords } from './correction';
import { PlaceItems, type PlaceWays } from './PlaceItems';
import { designWords, free, STATE_WORDS } from './placeModel';
import { refusalWords, Words } from './problems';

export const PUT_BACK_QUESTION = 'Was it fitted, or thrown away? Then leave it as it is.';

export interface SlipItemsProps {
  organisation: string;
  purchase: Purchase;
  slip: Slip;
  levels: readonly Level[];
  /** Why this person cannot change what was on the slip, or `null`. */
  why: string | null;
  ways?: PlaceWays;
  /** Open the chooser of items at once. */
  choose?: boolean;
}

interface Group {
  key: string;
  state: UnitState;
  design: string | null;
  units: SlipUnit[];
}

/** The units of one line, by where they are. */
function groups(units: readonly SlipUnit[]): Group[] {
  const out = new Map<string, Group>();
  for (const u of units) {
    const key = `${u.state} ${u.design ?? ''}`;
    const held = out.get(key) ?? { key, state: u.state, design: u.design, units: [] };
    held.units.push(u);
    out.set(key, held);
  }
  const order: UnitState[] = ['waiting', 'unsorted', 'placed', 'gone'];
  return [...out.values()].sort((a, b) => order.indexOf(a.state) - order.indexOf(b.state));
}

export function SlipItems({ organisation, purchase: p, slip, levels, why, ways, choose }: SlipItemsProps) {
  const [units, setUnits] = useState<SlipUnit[] | null>(null);
  const [words, setWords] = useState<string | null>(null);
  const [said, setSaid] = useState<string | null>(null);
  const [choosing, setChoosing] = useState(choose === true);
  const [putting, setPutting] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (choose) setChoosing(true);
  }, [choose]);
  useEffect(() => {
    let cancelled = false;
    fetchSlipUnits(organisation, p.id, slip.id).then(
      (u) => !cancelled && (setUnits(u.units), setWords(null)),
      (e: unknown) => !cancelled && setWords(refusalWords(e)),
    );
    return () => {
      cancelled = true;
    };
  }, [organisation, p.id, p.version, slip.id]);
  if (words !== null) return <Words text={words} />;
  if (units === null) return <p className="home__muted">Loading…</p>;
  const stopped = why ?? heldWords(units);
  const note = stopped !== null && (
    <p className="org-sub" data-testid="slip-items-why">
      {stopped}
    </p>
  );
  if (units.length === 0)
    return (
      <>
        <p className="org-sub">No items on this slip.</p>
        {note}
      </>
    );

  const edit = mayEdit(levels);
  const waiting = free(units);
  const mayPlace = mayReceive(levels) && ways !== undefined && slip.voidedAt === null && p.state !== 'voided';

  /** The slip is read again first, so that what is said matches what is shown. */
  async function sayAfterReading(outcome: string) {
    try {
      setUnits((await fetchSlipUnits(organisation, p.id, slip.id)).units);
    } catch (error) {
      setWords(refusalWords(error));
    }
    setSaid(outcome);
  }

  /** One press that changes a unit. */
  async function act(run: () => Promise<unknown>, done: string) {
    setBusy(true);
    setSaid(null);
    let outcome = done;
    try {
      await run();
      setPutting(null);
    } catch (error) {
      outcome = refusalSentence(error);
    }
    await sayAfterReading(outcome);
    setBusy(false);
  }

  async function check(u: SlipUnit) {
    try {
      const now = await fetchUnit(organisation, p.id, u.id);
      setUnits((all) => all?.map((x) => (x.id === u.id ? { ...x, ...now } : x)) ?? null);
    } catch (error) {
      setSaid(refusalSentence(error));
    }
  }

  const design = (id: string) => ways?.designs?.find((d) => d.designId === id);
  const serialOr = (u: SlipUnit) => u.serial || 'no serial';

  /** What can be done with one unit of a group, when anything can. */
  const actionFor = (u: SlipUnit): 'take-back' | 'put-back' | null => {
    if (u.state === 'unsorted' && edit) return 'take-back';
    if (u.state === 'gone' && (edit || (levels.includes('receive') && u.placedMine))) return 'put-back';
    return null;
  };

  return (
    <>
      <ul className="receive-slip__items" data-testid="slip-items">
        {p.lines.flatMap((l) => {
          const mine = units.filter((u) => u.line === l.id);
          if (mine.length === 0) return [];
          const name = l.part || l.model || l.description;
          return [
            <li key={l.id}>
              <strong>
                {mine.length} × {name}
              </strong>
              <ul className="place__states">
                {groups(mine).map((g) => {
                  const serials = g.units.map((u) => u.serial).filter(Boolean);
                  const without = g.units.length - serials.length;
                  const where = g.design === null ? undefined : design(g.design);
                  const unchecked = g.state === 'placed' && g.design !== null ? g.units.filter((u) => !u.checked) : [];
                  return (
                    <li key={g.key} data-testid="slip-state" data-state={g.state}>
                      <span className="place__state">
                        {g.units.length} {STATE_WORDS[g.state]}
                        {g.design !== null && (g.state !== 'gone' || where) && (g.state === 'unsorted' ? ' of ' : g.state === 'gone' ? ': ' : ' in ')}
                        {g.design !== null &&
                          (where && ways ? (
                            <button type="button" className="place__link" onClick={() => ways.openDesign(where)}>
                              {designWords(where, ways.designs!, ways.folderName)}
                            </button>
                          ) : g.state === 'gone' ? null : (
                            'a design'
                          ))}
                      </span>
                      {serials.length > 0 && <span className="org-mono place__serials"> {serials.join(', ')}</span>}
                      {without > 0 && <span className="org-sub"> {without} with no serial</span>}
                      {g.units.some((u) => u.claimed) && <span className="org-sub"> Someone is putting {g.units.length === 1 ? 'it' : 'some'} in now.</span>}
                      {unchecked.length > 0 && (
                        <button type="button" className="btn btn-small btn-quiet" onClick={() => void Promise.all(unchecked.slice(0, 20).map(check))}>
                          Check {unchecked.length === 1 ? 'it is' : 'they are'} still there
                        </button>
                      )}
                      {g.units.filter((u) => actionFor(u) !== null).map((u) =>
                        actionFor(u) === 'take-back' ? (
                          <span key={u.id} className="place__act">
                            <button
                              type="button"
                              className="btn btn-small"
                              disabled={busy}
                              aria-label={`Take back ${name} ${serialOr(u)}`}
                              onClick={() => void act(() => takeBackUnit(organisation, p.id, u.id), 'Taken back. It waits on this purchase.')}
                            >
                              Take back {g.units.length > 1 ? serialOr(u) : ''}
                            </button>
                          </span>
                        ) : putting === u.id ? (
                          <PutBack
                            key={u.id}
                            busy={busy}
                            name={`${name} ${serialOr(u)}`}
                            onCancel={() => setPutting(null)}
                            onPut={(reason) => void act(() => putUnitBack(organisation, p.id, u.id, reason), 'Put back to waiting.')}
                          />
                        ) : (
                          <span key={u.id} className="place__act">
                            <button type="button" className="btn btn-small" aria-label={`Put back to waiting ${name} ${serialOr(u)}`} onClick={() => (setSaid(null), setPutting(u.id))}>
                              Put back to waiting {g.units.length > 1 ? serialOr(u) : ''}
                            </button>
                          </span>
                        ),
                      )}
                    </li>
                  );
                })}
              </ul>
            </li>,
          ];
        })}
      </ul>
      {said !== null && (
        <p className="org-note" role="status" data-testid="slip-items-said">
          {said}
        </p>
      )}
      {mayPlace && waiting.length > 0 && !choosing && (
        <div className="org-actions">
          <button type="button" className="btn btn-main" onClick={() => (setSaid(null), setChoosing(true))}>
            Put items into a design
          </button>
        </div>
      )}
      {mayPlace && waiting.length > 0 && choosing && (
        <PlaceItems
          organisation={organisation}
          purchase={p.id}
          units={waiting}
          lines={p.lines}
          ways={ways}
          onClose={() => setChoosing(false)}
          onSent={(words) => {
            setChoosing(false);
            void sayAfterReading(words);
          }}
        />
      )}
      {note}
    </>
  );
}

function PutBack({ name, busy, onPut, onCancel }: { name: string; busy: boolean; onPut: (reason: string) => void; onCancel: () => void }) {
  const [reason, setReason] = useState('');
  return (
    <form
      className="org-box place__back"
      data-testid="put-back"
      aria-label={`Put ${name} back to waiting`}
      onSubmit={(e: FormEvent) => {
        e.preventDefault();
        if (reason.trim() !== '') onPut(reason.trim());
      }}
    >
      <p className="org-note">
        <span className="org-mono">{name}</span>. {PUT_BACK_QUESTION}
      </p>
      <label className="org-field">
        <span className="org-field__label">Why put it back</span>
        <input className="org-input" type="text" value={reason} maxLength={200} onChange={(e) => setReason(e.target.value)} />
      </label>
      <div className="org-actions">
        <button type="submit" className="btn btn-main" disabled={busy || reason.trim() === ''}>
          Put back to waiting
        </button>
        <button type="button" className="btn" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}
