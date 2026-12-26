// The slips of a purchase, on its page: what each held and where it is (`SlipItems`), its number,
// dates and carrier corrected, and voided. Without Edit a person changes only a slip they recorded (decision 2.1); the server
// checks that, and every other rule, again.

import { useEffect, useRef, useState, type FormEvent } from 'react';

import { slipDocument, slipSource, type DocumentSheet } from '../../print/documents';
import { DocumentPrint } from '../../print/DocumentPrint';
import { readThenPrint } from '../../print/latestPress';
import { getSession } from '../../state/sessionState';
import type { PlaceWays } from './PlaceItems';
import { SlipItems } from './SlipItems';

import {
  correctSlip,
  fetchPurchase,
  fetchSlipUnits,
  mayEdit,
  mayReceive,
  voidSlip,
  type Answered,
  type Level,
  type Purchase,
  type Slip,
  type SlipDelivery,
} from '../../api/purchases';
import { Confirm } from './Confirm';
import { CorrectUnits, unitsKey } from './CorrectUnits';
import type { PurchasesMemory } from './memory';
import { dayWords, hasPo, isoDay, looksLikeMoney } from './model';
import { MoneyNote, problemOf, recordedWords, refusalWords, Words, type Problem } from './problems';

export const VOID_SLIP_WORDS =
  'Voiding says this slip should not count, for example one typed twice. Its items are owed again. It cannot be undone. A slip cannot be voided once something on it has been put into a design.';

export interface SlipActs {
  organisation: string;
  /** Printed at the head of a slip. */
  organisationName: string;
  /** The signed-in account, to know which slips are its own. */
  me: string;
  memory: PurchasesMemory;
  onAnswered: (answer: Answered<Purchase>) => void;
  /** Open another purchase, which a clash named. */
  onOpen: (purchase: string, slip: string) => void;
  /** A slip to show open, such as one a clash named. */
  show?: string;
  /** The designs items can be put into. Absent: placing is not offered. */
  ways?: PlaceWays;
  /** A slip whose items are being chosen for a design, asked for from elsewhere on the page. */
  choose?: string | null;
}

export const mayChangeSlip = (p: Pick<Purchase, 'state'>, slip: Slip, levels: readonly Level[], me: string): boolean =>
  slip.voidedAt === null && p.state !== 'voided' && (mayEdit(levels) || (mayReceive(levels) && slip.createdBy === me));

/** Why the signed-in person cannot change what was on a slip, or `null`. */
export function whyNoChange(p: Pick<Purchase, 'state'>, slip: Slip, levels: readonly Level[], me: string): string | null {
  if (mayChangeSlip(p, slip, levels, me)) return null;
  if (p.state === 'voided') return 'This purchase is void, so nothing on it can be changed.';
  if (slip.voidedAt !== null) return 'This slip is void, so it cannot be changed.';
  return 'Counts and serials can be changed by the person who recorded this slip, or someone with Edit.';
}

export const slipName = (s: Pick<Slip, 'number'>): string => (s.number === '' ? 'Slip with no number' : `Slip ${s.number}`);

export function Slips({ purchase: p, levels, acts }: { purchase: Purchase; levels: readonly Level[]; acts?: SlipActs }) {
  if (p.slips.length === 0) return null;
  return (
    <ul className="org-rows" data-testid="purchase-slips">
      {p.slips.map((slip) => (
        <SlipRow key={slip.id} purchase={p} levels={levels} slip={slip} acts={acts} />
      ))}
    </ul>
  );
}

interface Kept {
  words: SlipDelivery;
  noNumber: boolean;
}

const keptOf = (s: Slip): Kept => ({ words: { number: s.number, shippedOn: s.shippedOn, receivedOn: s.receivedOn, carrier: s.carrier }, noNumber: s.number === '' });

function SlipRow({ purchase: p, levels, slip, acts }: { purchase: Purchase; levels: readonly Level[]; slip: Slip; acts?: SlipActs }) {
  const key = `slip:${p.id}:${slip.id}`;
  const shown = acts?.show === slip.id;
  const [editing, setEditing] = useState(() => acts?.memory.drafts.has(key) ?? false);
  const [items, setItems] = useState(shown);
  const unitsDraft = acts === undefined ? '' : unitsKey(p.id, slip.id);
  const [units, setUnits] = useState(() => acts?.memory.drafts.has(unitsDraft) ?? false);
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [words, setWords] = useState<string | null>(null);
  const [printing, setPrinting] = useState<DocumentSheet | null>(null);
  const [reading, setReading] = useState(false);
  const chosen = acts?.choose === slip.id;
  useEffect(() => {
    if (chosen) setItems(true);
  }, [chosen]);
  const row = useRef<HTMLLIElement>(null);
  useEffect(() => {
    if (shown) row.current?.scrollIntoView({ block: 'nearest' });
  }, [shown]);
  const may = acts !== undefined && mayChangeSlip(p, slip, levels, acts.me);

  /** The slip's items are read as they are now, then shown in the print preview. The button is not disabled
   * meanwhile: it would lose the focus, which closing the preview gives back to it. */
  async function print() {
    if (!acts || reading) return;
    setReading(true);
    setWords(null);
    try {
      await readThenPrint(
        () => fetchSlipUnits(acts.organisation, p.id, slip.id),
        (held) => {
          // A name is known here only for the person signed in.
          const by = slip.createdBy === acts.me ? (getSession()?.address ?? null) : null;
          setPrinting(slipDocument(slipSource(p), slip, held, acts.organisationName, by));
        },
      );
    } catch (error) {
      setWords(refusalWords(error));
    }
    setReading(false);
  }

  async function voidIt() {
    if (!acts) return;
    setAsking(false);
    setBusy(true);
    setWords(null);
    try {
      acts.onAnswered(await voidSlip(acts.organisation, p.id, slip.id, p.version));
    } catch (error) {
      if (problemOf(error).kind === 'moved') {
        setWords('Someone else changed this purchase, so nothing was done. It is loaded again; try once more if it is still right.');
        await fetchPurchase(acts.organisation, p.id).then(acts.onAnswered, (e: unknown) => setWords(refusalWords(e)));
      } else setWords(refusalWords(error));
    }
    setBusy(false);
  }

  return (
    <li ref={row} className={shown ? 'org-row receive-slip receive-slip--shown' : 'org-row receive-slip'} data-testid="purchase-slip">
      <div className="receive-slip__head">
        <div className="org-row__main">
          <div>
            <strong>{slipName(slip)}</strong>
            {slip.voidedAt !== null && <span className="org-tag">void</span>}
          </div>
          <div className="org-sub">
            {[
              `Received ${dayWords(slip.receivedOn !== '' ? slip.receivedOn : isoDay(slip.createdAt))}`,
              `${slip.units} ${slip.units === 1 ? 'item' : 'items'}`,
              slip.shippedOn !== '' ? `shipped ${dayWords(slip.shippedOn)}` : '',
              slip.carrier,
            ]
              .filter(Boolean)
              .join(' · ')}
          </div>
        </div>
        {acts && (
          <div className="org-row__actions org-actions">
            {!units && (
              <button type="button" className="btn btn-small btn-quiet" aria-expanded={items} aria-label={`${items ? 'Hide' : 'Show'} items on ${slipName(slip)}`} onClick={() => setItems((v) => !v)}>
                {items ? 'Hide items' : 'Items'}
              </button>
            )}
            <button type="button" className="btn btn-small btn-quiet" aria-busy={reading} aria-label={`Print the slip: ${slipName(slip)}`} onClick={() => void print()}>
              Print the slip
            </button>
            {may && !units && (
              <button type="button" className="btn btn-small" aria-label={`Counts and serials on ${slipName(slip)}`} onClick={() => setUnits(true)}>
                Counts and serials
              </button>
            )}
            {may && !editing && (
              <button type="button" className="btn btn-small" aria-label={`Number and dates on ${slipName(slip)}`} onClick={() => setEditing(true)}>
                Number and dates
              </button>
            )}
            {may && (
              <button type="button" className="btn btn-small btn-danger" disabled={busy} aria-label={`Void ${slipName(slip)}`} onClick={() => setAsking(true)}>
                Void
              </button>
            )}
          </div>
        )}
      </div>
      {items && !units && acts && (
        <SlipItems purchase={p} slip={slip} organisation={acts.organisation} levels={levels} why={whyNoChange(p, slip, levels, acts.me)} ways={acts.ways} choose={chosen} />
      )}
      {units && acts && <CorrectUnits purchase={p} slip={slip} acts={acts} why={whyNoChange(p, slip, levels, acts.me)} onDone={() => (setUnits(false), setItems(true))} />}
      {editing && acts && may && <SlipCorrection purchase={p} slip={slip} acts={acts} edit={mayEdit(levels)} draftKey={key} onDone={() => setEditing(false)} />}
      <Words text={words} />
      {printing && <DocumentPrint sheet={printing} onClose={() => setPrinting(null)} />}
      {asking && (
        <Confirm title={`Void ${slipName(slip).toLowerCase()}?`} yes="Void the slip" danger busy={busy} onNo={() => setAsking(false)} onYes={() => void voidIt()}>
          <p>{VOID_SLIP_WORDS}</p>
        </Confirm>
      )}
    </li>
  );
}

function SlipCorrection({ purchase: p, slip, acts, edit, draftKey, onDone }: { purchase: Purchase; slip: Slip; acts: SlipActs; edit: boolean; draftKey: string; onDone: () => void }) {
  const [kept, setKept] = useState<Kept>(() => (acts.memory.drafts.get(draftKey) as Kept | undefined) ?? keptOf(slip));
  const [problem, setProblem] = useState<Problem | null>(null);
  const [reason, setReason] = useState('');
  const [busy, setBusy] = useState(false);

  function keep(next: Kept) {
    acts.memory.drafts.set(draftKey, next);
    setKept(next);
  }
  const set = (patch: Partial<SlipDelivery>) => {
    setProblem(null);
    keep({ ...kept, words: { ...kept.words, ...patch } });
  };

  function done() {
    acts.memory.drafts.delete(draftKey);
    onDone();
  }

  async function save(anyway?: string) {
    setProblem(null);
    if (!kept.noNumber && !hasPo(kept.words.number)) return setProblem({ kind: 'words', words: 'Give the slip number, or tick "Not on the box".' });
    setBusy(true);
    try {
      const answer = await correctSlip(acts.organisation, p.id, slip.id, p.version, { ...kept.words, number: kept.noNumber ? '' : kept.words.number.trim(), carrier: kept.words.carrier.trim() }, anyway);
      done();
      acts.onAnswered(answer);
    } catch (error) {
      const found = problemOf(error);
      setProblem(found);
      // What is typed stays; the purchase's new version is read so the next try can be made.
      if (found.kind === 'moved') await fetchPurchase(acts.organisation, p.id).then(acts.onAnswered, (e: unknown) => setProblem({ kind: 'words', words: refusalWords(e) }));
      setBusy(false);
    }
  }

  return (
    <form
      className="org-box receive-slip__form"
      data-testid="slip-correct"
      noValidate
      onSubmit={(e: FormEvent) => {
        e.preventDefault();
        void save();
      }}
    >
      <div className="receive__fields">
        <div>
          <label className="org-field">
            <span className="org-field__label">Slip number</span>
            <input className="org-input org-mono" type="text" value={kept.noNumber ? '' : kept.words.number} disabled={kept.noNumber} maxLength={64} onChange={(e) => set({ number: e.target.value })} />
          </label>
          <label className="org-radio receive__tick">
            <input type="checkbox" checked={kept.noNumber} onChange={(e) => (setProblem(null), keep({ ...kept, noNumber: e.target.checked }))} /> Not on the box
          </label>
        </div>
        <label className="org-field">
          <span className="org-field__label">Shipped</span>
          <input className="org-input" type="date" value={kept.words.shippedOn} onChange={(e) => set({ shippedOn: e.target.value })} />
        </label>
        <label className="org-field">
          <span className="org-field__label">Received</span>
          <input className="org-input" type="date" value={kept.words.receivedOn} onChange={(e) => set({ receivedOn: e.target.value })} />
        </label>
        <label className="org-field">
          <span className="org-field__label">Carrier</span>
          <input className="org-input" type="text" value={kept.words.carrier} maxLength={80} onChange={(e) => set({ carrier: e.target.value })} />
          <MoneyNote show={looksLikeMoney(kept.words.carrier)} />
        </label>
      </div>
      {problem?.kind === 'words' && <Words text={problem.words} />}
      {problem?.kind === 'moved' && (
        <p className="org-note" role="alert">
          Someone else changed this purchase, so nothing was saved. It is loaded again and what you typed is still here; save it if it is still right.
        </p>
      )}
      {problem?.kind === 'slip' && (
        <div className="receive__recorded" role="alert" data-testid="slip-clash">
          <p className="org-note">
            {recordedWords(problem.recorded)} Nothing was saved.{!edit && ' If this is another delivery, someone with Edit can record the number.'}
          </p>
          <div className="org-actions">
            <button type="button" className="btn btn-small" onClick={() => acts.onOpen(problem.recorded.purchase, problem.recorded.slip)}>
              Open it
            </button>
          </div>
          {edit && (
            <>
              <label className="org-field">
                <span className="org-field__label">Why record it anyway</span>
                <input className="org-input" type="text" value={reason} maxLength={200} placeholder="The supplier used the number twice" onChange={(e) => setReason(e.target.value)} />
                <MoneyNote show={looksLikeMoney(reason)} />
              </label>
              <div className="org-actions">
                <button type="button" className="btn" disabled={busy || reason.trim() === ''} onClick={() => void save(reason.trim())}>
                  Record anyway
                </button>
              </div>
            </>
          )}
        </div>
      )}
      <div className="org-actions">
        <button type="submit" className="btn btn-main" disabled={busy}>
          Save the slip
        </button>
        <button type="button" className="btn" onClick={done}>
          Cancel
        </button>
      </div>
    </form>
  );
}
