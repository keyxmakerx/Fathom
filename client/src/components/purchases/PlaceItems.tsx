// "Put items into a design" on a slip (ADR-0111 decision 7). With Draw on the design chosen, it
// opens there with its sort panel holding the items; with Read alone, they go to its Unsorted,
// all or none, for someone who draws to sort. With no design to open, they wait here.

import { useState, type FormEvent } from 'react';

import type { DesignSummary } from '../../api/designs';
import { MAX_PER_CALL, offerUnits, refusalSentence } from '../../api/placing';
import { PurchaseConflict, type ReceiverLine, type SlipUnit } from '../../api/purchases';
import { canDrawFor } from '../design/useDesignSession';
import { designWords, placeRows } from './placeModel';
import type { PlaceRequest } from './placeRequest';

export const NO_DESIGN_WORDS = 'You cannot open any design, so these wait on this purchase until someone who can puts them into one.';
export const READ_ONLY_WORDS = 'You can read this design but not draw in it. Send the items to its Unsorted, and someone who draws there puts them in.';

export interface PlaceWays {
  /** The designs the signed-in person can open. `null` while they are being read. */
  designs: readonly DesignSummary[] | null;
  folderName(scopeId: string): string;
  /** Open a design in Inventory; with a request, its Unsorted opens holding those units. */
  openDesign(design: DesignSummary, request?: PlaceRequest): void;
}

export interface PlaceItemsProps {
  organisation: string;
  purchase: string;
  /** Waiting units nobody is putting in. */
  units: readonly SlipUnit[];
  lines: readonly ReceiverLine[];
  ways: PlaceWays;
  onClose(): void;
  /** Units were sent to a design's Unsorted. */
  onSent(words: string): void;
}

const lineName = (l: ReceiverLine | undefined): string => (l ? l.part || l.model || l.description : 'Item');

export function PlaceItems({ organisation, purchase, units, lines, ways, onClose, onSent }: PlaceItemsProps) {
  const [ticked, setTicked] = useState<ReadonlySet<string>>(() => new Set(units.slice(0, MAX_PER_CALL).map((u) => u.id)));
  const [chosen, setChosen] = useState('');
  const [busy, setBusy] = useState(false);
  const [words, setWords] = useState<string | null>(null);
  const designs = ways.designs;
  const design = designs?.find((d) => d.designId === chosen) ?? (designs?.length === 1 ? designs[0] : undefined);
  const picked = units.filter((u) => ticked.has(u.id));
  const draws = design !== undefined && canDrawFor(design.capability);
  const tooMany = picked.length > MAX_PER_CALL;

  const toggle = (id: string) =>
    setTicked((t) => {
      const next = new Set(t);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  async function send() {
    if (!design) return;
    setBusy(true);
    setWords(null);
    try {
      await offerUnits(organisation, design.designId, picked.map((u) => u.id));
      onSent(`${picked.length} ${picked.length === 1 ? 'item is' : 'items are'} in the Unsorted of ${designWords(design, designs!, ways.folderName)}.`);
    } catch (error) {
      if (error instanceof PurchaseConflict && error.conflict.kind === 'refused') {
        const why = error.conflict.units.map((r) => {
          const u = units.find((x) => x.id === r.id);
          return `${[lineName(lines.find((l) => l.id === u?.line)), u?.serial].filter(Boolean).join(' ')} (${r.why})`;
        });
        setWords(`Nothing was sent. ${why.join('; ')}.`);
      } else setWords(`Nothing was sent. ${refusalSentence(error)}`);
      setBusy(false);
    }
  }

  function submit(e: FormEvent) {
    e.preventDefault();
    if (!design || picked.length === 0 || tooMany) return;
    if (draws) ways.openDesign(design, { designId: design.designId, purchase, units: placeRows(picked, lines) });
    else void send();
  }

  if (designs !== null && designs.length === 0) {
    return (
      <div className="org-box place" data-testid="place-items">
        <p className="org-note">{NO_DESIGN_WORDS}</p>
        <div className="org-actions">
          <button type="button" className="btn" onClick={onClose}>
            Close
          </button>
        </div>
      </div>
    );
  }
  return (
    <form className="org-box place" data-testid="place-items" onSubmit={submit}>
      <fieldset className="place__units">
        <legend>
          Which items ({picked.length} of {units.length})
        </legend>
        {units.length > 1 && (
          <div className="org-actions">
            <button type="button" className="btn btn-small btn-quiet" onClick={() => setTicked(picked.length === 0 ? new Set(units.slice(0, MAX_PER_CALL).map((u) => u.id)) : new Set())}>
              {picked.length === 0 ? 'Tick all' : 'Untick all'}
            </button>
          </div>
        )}
        <ul className="place__list">
          {units.map((u) => (
            <li key={u.id}>
              <label className="org-radio place__unit">
                <input type="checkbox" checked={ticked.has(u.id)} onChange={() => toggle(u.id)} />
                <span>
                  {lineName(lines.find((l) => l.id === u.line))} <span className="org-mono">{u.serial || 'no serial'}</span>
                </span>
              </label>
            </li>
          ))}
        </ul>
      </fieldset>
      {designs === null ? (
        <p className="home__muted">Loading your designs…</p>
      ) : (
        <label className="org-field">
          <span className="org-field__label">Which design</span>
          <select className="org-input" value={design?.designId ?? ''} onChange={(e) => (setWords(null), setChosen(e.target.value))}>
            <option value="" disabled>
              Choose a design
            </option>
            {designs.map((d) => (
              <option key={d.designId} value={d.designId}>
                {designWords(d, designs, ways.folderName)}
                {canDrawFor(d.capability) ? '' : ' (read only)'}
              </option>
            ))}
          </select>
        </label>
      )}
      {design && !draws && <p className="org-note">{READ_ONLY_WORDS}</p>}
      {tooMany && <p className="org-note">At most {MAX_PER_CALL} at a time. Untick some.</p>}
      {words !== null && (
        <p className="org-note" role="alert">
          {words}
        </p>
      )}
      <div className="org-actions">
        <button type="submit" className="btn btn-main" disabled={busy || design === undefined || picked.length === 0 || tooMany}>
          {design && !draws ? 'Send to its Unsorted' : 'Put them in'}
        </button>
        <button type="button" className="btn" onClick={onClose}>
          Cancel
        </button>
      </div>
    </form>
  );
}
