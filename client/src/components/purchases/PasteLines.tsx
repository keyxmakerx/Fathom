// The "Paste the lines" dialog: paste, read, look, then fill in the form. The text passes
// Inventory's paste reader and the redaction gate before any of it is shown back, and nothing on
// the slip changes until the person says so.

import { useMemo, useRef, useState } from 'react';

import type { ReceiverLine } from '../../api/purchases';
import '../inventory/inventory.css';
import { gatePastedTable, splitRowNote, type GatedTable } from '../inventory/paste';
import { useGhostRef } from '../shell/ghost';
import { useModal } from '../shell/useModal';
import { FIELD_WORDS, planSlip, readTable, type Change, type Plan } from './pasteLines';
import { redact } from './problems';
import type { SlipDraft } from './receiving';

export const NO_HEADINGS =
  'No row of column headings was found, so nothing was read. Copy the headings with the rows, for example: Line, Part number, Shipped, Back order, Serials.';

interface Read {
  headings: string[];
  gated: GatedTable;
  above: number;
}

export interface PasteLinesProps {
  draft: SlipDraft;
  lines: readonly ReceiverLine[];
  onCancel: () => void;
  onApply: (plan: Plan) => void;
}

const target = (c: Change) => {
  if ('line' in c.at) {
    const l = c.at.line;
    return { where: l.number === '' ? 'On the order' : `Line ${l.number}`, what: l.part || l.model || l.description };
  }
  return { where: c.at.item ? 'Item already typed' : 'Not on the order', what: c.words.part || c.words.model || c.words.description };
};

export function PasteLines({ draft, lines, onCancel, onApply }: PasteLinesProps) {
  const [text, setText] = useState('');
  const [read, setRead] = useState<Read | null>(null);
  const [ticked, setTicked] = useState<ReadonlySet<number>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const dialog = useRef<HTMLDivElement>(null);
  const wash = useGhostRef(dialog);
  useModal(dialog, onCancel);

  const plan = useMemo(() => {
    if (read === null) return null;
    const { gated, headings, above } = read;
    const unticked = gated.splitRows.filter((i) => i > 0 && !ticked.has(i));
    return planSlip(headings, gated.clean, above, new Set(unticked), draft, lines);
  }, [read, ticked, draft, lines]);

  async function readIt() {
    setError(null);
    const found = readTable(text);
    if (found === null) return setError(NO_HEADINGS);
    setBusy(true);
    try {
      const gated = await gatePastedTable(found.table, redact);
      setTicked(new Set());
      setRead({ headings: found.table[0]!, gated, above: found.above });
    } catch {
      setError('This could not be checked for passwords, so nothing was read.');
    }
    setBusy(false);
  }

  const tick = (row: number, on: boolean) => {
    const next = new Set(ticked);
    if (on) next.add(row);
    else next.delete(row);
    setTicked(next);
  };

  // Ticked rows come in as the gate left them; the others are not brought in at all.
  // The headings are only shown, never filled in, so they need no tick.
  const splitRows = read?.gated.splitRows.filter((i) => i > 0) ?? [];

  return (
    <div className="inv-paste receive-paste" role="dialog" aria-modal="true" aria-label="Paste the lines" ref={wash}>
      <div className="inv-paste__box" data-testid="paste-lines">
        <h2>Paste the lines</h2>
        {plan === null ? (
          <>
            <p className="inv-paste__muted">
              Rows copied from a spreadsheet or a CSV file, with their row of column headings. Line number, part number, model, description, condition, shipped, back order and serials are read. Prices and licence keys are never kept.
              Pasted text passes the redaction gate, and you see what it comes to before the slip changes.
            </p>
            <textarea aria-label="Pasted rows" data-gate="self" rows={8} value={text} spellCheck={false} onChange={(e) => (setError(null), setText(e.target.value))} autoFocus />
          </>
        ) : (
          <>
            <p className="inv-paste__muted">
              Read from your headings: {plan.read.map((r) => `${r.heading} (${FIELD_WORDS[r.field]})`).join(', ')}. Rows are numbered from the headings, row 1.
            </p>
            {plan.changes.length === 0 ? (
              <p role="status">Nothing here can be filled in.</p>
            ) : (
              <table className="inv-paste__preview" aria-label="What will be filled in">
                <thead>
                  <tr>
                    <th>Goes to</th>
                    <th>Shipped</th>
                    <th>Serials</th>
                    <th>To come</th>
                  </tr>
                </thead>
                <tbody>
                  {plan.changes.map((c) => {
                    const { where, what } = target(c);
                    return (
                      <tr key={c.rows.join()} data-testid="paste-change">
                        <td>
                          <strong>{where}</strong>
                          <div>{what}</div>
                          {c.notes.map((n) => (
                            <div key={n} className="receive-paste__note">
                              {n}
                            </div>
                          ))}
                        </td>
                        <td>{c.count ?? ''}</td>
                        <td className="org-mono">
                          {c.serials?.map((s, i) => (
                            <div key={i} className={s.length <= 24 ? 'receive-paste__serial' : undefined}>
                              {s}
                            </div>
                          ))}
                        </td>
                        <td>{c.toCome ?? ''}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
            {plan.left.length > 0 && (
              <div data-testid="paste-left">
                <strong>Not brought in</strong>
                <ul className="receive-paste__left">
                  {plan.left.map((l, i) => (
                    <li key={i}>{l}</li>
                  ))}
                </ul>
              </div>
            )}
            {splitRows.length > 0 && (
              <fieldset className="inv-paste__split" aria-label="Rows with a split password">
                {splitRows.map((i) => (
                  <label key={i}>
                    <input type="checkbox" checked={ticked.has(i)} onChange={(e) => tick(i, e.target.checked)} /> {splitRowNote(i + 1)}
                  </label>
                ))}
              </fieldset>
            )}
          </>
        )}
        {error && (
          <p className="home__error" role="alert">
            {error}
          </p>
        )}
        <div className="inv-paste__actions">
          <button type="button" className="btn btn-quiet" onClick={onCancel}>
            Cancel
          </button>
          {plan === null ? (
            <button type="button" className="btn btn-main" disabled={busy || text.trim() === ''} onClick={() => void readIt()}>
              {busy ? 'Reading…' : 'Read the lines'}
            </button>
          ) : (
            <>
              <button type="button" className="btn" onClick={() => setRead(null)}>
                Change the text
              </button>
              <button type="button" className="btn btn-main" disabled={plan.changes.length === 0} onClick={() => onApply(plan)}>
                Fill in the slip
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
