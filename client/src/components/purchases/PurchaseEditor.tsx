// A new purchase, or a change to one. The draft is kept until it is saved or cancelled, so a
// refusal, a clash or a look at another purchase loses nothing typed. A new one started from a
// design's stock also has lines, added once the purchase is.

import { useEffect, useState, type FormEvent } from 'react';

import {
  addLine,
  changePurchase,
  createPurchase,
  createSupplier,
  fetchPurchase,
  fetchSuppliers,
  renameSupplier,
  type Answered,
  type Header,
  type Purchase,
  type Supplier,
} from '../../api/purchases';
import { rebase, sameFields, looksLikeMoney, hasPo } from './model';
import type { PurchasesMemory } from './memory';
import { MoneyNote, problemOf, recordedWords, refusalWords, Words, type Problem } from './problems';

/** The supplier chosen is one not yet added. */
export const NEW_SUPPLIER = 'new';

export interface PurchaseDraft extends Header {
  /** A supplier's id, `NEW_SUPPLIER`, or empty. */
  supplier: string;
  newSupplier: string;
}

export interface OrderLine {
  model: string;
  quantity: string;
}

interface Kept {
  draft: PurchaseDraft;
  base: PurchaseDraft;
  version: number;
  /** A new purchase's only. */
  lines?: OrderLine[];
}

/** The draft of a new purchase with these lines, to be kept under `new`. */
export const orderDraft = (lines: readonly { model: string; quantity: number }[]): Kept => ({
  draft: draftOf(null),
  base: draftOf(null),
  version: 0,
  lines: lines.map((l) => ({ model: l.model, quantity: String(l.quantity) })),
});

const validQuantity = (words: string): boolean => /^\d+$/.test(words.trim()) && Number(words) >= 1 && Number(words) <= 100_000;

/** Adds the lines one at a time, and answers the purchase as it then is with any that were refused. */
export async function addOrderLines(organisation: string, made: Answered<Purchase>, lines: readonly OrderLine[]) {
  let saved = made;
  const missed: string[] = [];
  for (const l of lines) {
    try {
      saved = await addLine(organisation, saved.body.id, saved.body.version, {
        number: '',
        part: '',
        model: l.model,
        description: '',
        quantity: Number(l.quantity),
        condition: '',
        useAt: '',
        note: '',
      });
    } catch (error) {
      missed.push(`${l.model} × ${l.quantity.trim()} (${refusalWords(error)})`);
    }
  }
  return { saved, missed };
}

export const draftOf = (p: Purchase | null): PurchaseDraft => ({
  supplier: p?.supplier?.id ?? '',
  newSupplier: '',
  poNumber: p?.poNumber ?? '',
  deliverTo: p?.deliverTo ?? '',
  contact: p?.contact ?? '',
  orderedOn: p?.orderedOn ?? '',
  dueOn: p?.dueOn ?? '',
  supplierOrder: p?.supplierOrder ?? '',
  reference: p?.reference ?? '',
});

const headerOf = ({ supplier: _s, newSupplier: _n, ...header }: PurchaseDraft): Header => header;

const FIELD_WORDS: Record<keyof PurchaseDraft, string> = {
  supplier: 'Supplier',
  newSupplier: 'New supplier',
  poNumber: 'PO number',
  orderedOn: 'Ordered',
  dueOn: 'Due',
  supplierOrder: 'Supplier order',
  reference: 'Reference',
  deliverTo: 'Deliver to',
  contact: 'Contact',
};

export interface PurchaseEditorProps {
  organisation: string;
  /** `null` for a new one. */
  purchase: Purchase | null;
  memory: PurchasesMemory;
  onSaved: (saved: Answered<Purchase>) => void;
  onCancel: () => void;
  /** Open another purchase, which a clash named. */
  onOpen: (purchase: string) => void;
}

export function PurchaseEditor({ organisation, purchase, memory, onSaved, onCancel, onOpen }: PurchaseEditorProps) {
  const key = purchase === null ? 'new' : `edit:${purchase.id}`;
  const [kept, setKept] = useState<Kept>(() => (memory.drafts.get(key) as Kept | undefined) ?? { draft: draftOf(purchase), base: draftOf(purchase), version: purchase?.version ?? 0 });
  const { draft } = kept;
  const [suppliers, setSuppliers] = useState<Supplier[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<Problem | null>(null);
  const [also, setAlso] = useState<string | null>(null);
  const [reason, setReason] = useState('');
  const [renaming, setRenaming] = useState<string | null>(null);
  const lines = kept.lines ?? [];
  const typed = purchase?.typedSupplier ?? null;

  function keep(next: Kept) {
    memory.drafts.set(key, next);
    setKept(next);
  }
  const set = (field: keyof PurchaseDraft, value: string) => keep({ ...kept, draft: { ...draft, [field]: value } });

  function loadSuppliers() {
    fetchSuppliers(organisation).then(
      (a) => setSuppliers([...a.body].sort((x, y) => x.name.localeCompare(y.name))),
      (e: unknown) => setProblem({ kind: 'words', words: refusalWords(e) }),
    );
  }
  useEffect(loadSuppliers, [organisation]);

  const nameOf = (id: string) => suppliers?.find((s) => s.id === id)?.name ?? 'that supplier';
  const chosen = suppliers?.find((s) => s.id === draft.supplier) ?? null;

  async function save(anyway?: string) {
    setProblem(null);
    setAlso(null);
    if (draft.supplier === '' || (draft.supplier === NEW_SUPPLIER && draft.newSupplier.trim() === '')) {
      setProblem({ kind: 'words', words: draft.supplier === '' ? 'Choose a supplier.' : 'Give the new supplier a name.' });
      return;
    }
    const bad = lines.find((l) => !validQuantity(l.quantity));
    if (bad) {
      setProblem({ kind: 'words', words: `The quantity of ${bad.model} should be a whole number from 1 to 100,000.` });
      return;
    }
    setBusy(true);
    try {
      let now = kept;
      if (draft.supplier === NEW_SUPPLIER) {
        const added = await createSupplier(organisation, draft.newSupplier.trim());
        // Chosen at once, so a second try does not add it again.
        now = { ...kept, draft: { ...draft, supplier: added.id, newSupplier: '' } };
        keep(now);
        setSuppliers((all) => [...(all ?? []), added]);
      }
      const header = headerOf(now.draft);
      const saved =
        purchase === null
          ? await createPurchase(organisation, now.draft.supplier, header)
          : await changePurchase(organisation, purchase.id, now.version, now.draft.supplier, header, anyway);
      memory.drafts.delete(key);
      const { saved: whole, missed } = await addOrderLines(organisation, saved, now.lines ?? []);
      if (missed.length > 0) {
        memory.said = { purchase: whole.body.id, words: `The purchase was added. Check its lines, because these may not have been: ${missed.join('; ')}.` };
      }
      onSaved(whole);
    } catch (error) {
      setProblem(problemOf(error));
      setBusy(false);
    }
  }

  async function loadAgain() {
    if (purchase === null) return;
    setBusy(true);
    try {
      const fresh = (await fetchPurchase(organisation, purchase.id)).body;
      const next = draftOf(fresh);
      const merged = rebase(kept.draft, kept.base, next);
      keep({ draft: merged.draft, base: next, version: fresh.version });
      setProblem(null);
      setAlso(
        merged.both.length === 0
          ? 'Loaded again. What you typed is still here; save when it is right.'
          : `Loaded again. They also changed ${merged.both.map((k) => FIELD_WORDS[k]).join(', ')}; saving puts yours in its place.`,
      );
    } catch (error) {
      setProblem({ kind: 'words', words: refusalWords(error) });
    }
    setBusy(false);
  }

  async function rename() {
    if (chosen === null || renaming === null) return;
    setBusy(true);
    setProblem(null);
    try {
      const renamed = await renameSupplier(organisation, chosen.id, chosen.version, renaming.trim());
      setSuppliers((all) => (all ?? []).map((s) => (s.id === renamed.id ? renamed : s)));
      setRenaming(null);
    } catch (error) {
      const found = problemOf(error);
      // The new list carries the new version; the name typed stays in its box.
      if (found.kind === 'moved') loadSuppliers();
      setProblem(found.kind === 'moved' ? { kind: 'words', words: 'Someone else changed this supplier. Its name is loaded again; save yours once more if it is still right.' } : found);
    }
    setBusy(false);
  }

  function cancel() {
    memory.drafts.delete(key);
    onCancel();
  }

  const text = (field: keyof PurchaseDraft, label: string, max: number, hint?: string, readByReceivers = true) => (
    <label className="org-field">
      <span className="org-field__label">{label}</span>
      <input className="org-input" type="text" value={draft[field]} maxLength={max} onChange={(e) => set(field, e.target.value)} />
      {hint && <span className="org-field__hint">{hint}</span>}
      <MoneyNote show={readByReceivers && looksLikeMoney(draft[field])} />
    </label>
  );
  const date = (field: 'orderedOn' | 'dueOn', label: string) => (
    <label className="org-field">
      <span className="org-field__label">{label}</span>
      <input className="org-input" type="date" value={draft[field]} onChange={(e) => set(field, e.target.value)} />
    </label>
  );

  return (
    <form
      className="org-form purchase__form"
      data-testid="purchase-form"
      noValidate
      onSubmit={(e: FormEvent) => {
        e.preventDefault();
        void save();
      }}
    >
      {lines.length > 0 && (
        <fieldset className="purchase__order" data-testid="order-lines">
          <legend className="org-field__label">Lines</legend>
          <ul className="purchase__order-lines">
            {lines.map((l, i) => (
              <li key={l.model}>
                <span className="org-mono">{l.model}</span>
                <input
                  className="org-input"
                  type="text"
                  inputMode="numeric"
                  aria-label={`Quantity of ${l.model}`}
                  value={l.quantity}
                  maxLength={6}
                  onChange={(e) => keep({ ...kept, lines: lines.map((x, at) => (at === i ? { ...x, quantity: e.target.value } : x)) })}
                />
                <button type="button" className="btn btn-small btn-quiet" aria-label={`Remove ${l.model}`} onClick={() => keep({ ...kept, lines: lines.filter((_, at) => at !== i) })}>
                  Remove
                </button>
              </li>
            ))}
          </ul>
          <span className="org-field__hint">What is short of the level you keep. Where each is for, and prices, can be added to a line once this is saved.</span>
        </fieldset>
      )}
      <label className="org-field">
        <span className="org-field__label">Supplier</span>
        <select className="org-input" value={draft.supplier} onChange={(e) => set('supplier', e.target.value)} disabled={suppliers === null}>
          <option value="">{suppliers === null ? 'Loading…' : 'Choose a supplier…'}</option>
          {(suppliers ?? []).map((s) => (
            <option key={s.id} value={s.id}>
              {s.name}
            </option>
          ))}
          <option value={NEW_SUPPLIER}>Add a new supplier…</option>
        </select>
        {typed !== null && draft.supplier === '' && (
          <span className="org-field__hint">
            The slip says {typed}.{' '}
            <button type="button" className="org-link" onClick={() => keep({ ...kept, draft: { ...draft, supplier: NEW_SUPPLIER, newSupplier: typed } })}>
              Add it as a supplier
            </button>
          </span>
        )}
      </label>
      {draft.supplier === NEW_SUPPLIER && text('newSupplier', 'Supplier’s name', 120)}
      {chosen !== null &&
        (renaming === null ? (
          <div className="org-actions">
            <button type="button" className="btn btn-small btn-quiet" onClick={() => setRenaming(chosen.name)}>
              Rename this supplier
            </button>
          </div>
        ) : (
          <div className="org-inline">
            <label className="org-field">
              <span className="org-field__label">New name, on every purchase from them</span>
              <input className="org-input" type="text" value={renaming} maxLength={120} onChange={(e) => setRenaming(e.target.value)} />
              <MoneyNote show={looksLikeMoney(renaming)} />
            </label>
            <button type="button" className="btn" disabled={busy || renaming.trim() === ''} onClick={() => void rename()}>
              Save the name
            </button>
            <button type="button" className="btn btn-quiet" onClick={() => setRenaming(null)}>
              Keep the old name
            </button>
          </div>
        ))}
      {text('poNumber', 'PO number', 64, 'Leave it empty if there is none yet.')}
      <div className="purchase__pair">
        {date('orderedOn', 'Ordered')}
        {date('dueOn', 'Due')}
      </div>
      {text('supplierOrder', 'Supplier’s order number', 64)}
      {text('reference', 'Reference', 120)}
      {text('deliverTo', 'Deliver to', 200)}
      {text('contact', 'Contact', 200, 'One line, such as a name and a phone number. It can be left empty.')}

      {also && (
        <p className="org-note" role="status">
          {also}
        </p>
      )}
      {problem?.kind === 'words' && <Words text={problem.words} />}
      {problem?.kind === 'moved' && (
        <div className="org-box" role="alert">
          <p className="org-note">Someone else changed this purchase since you opened it. Nothing was saved, and what you typed is still here.</p>
          <button type="button" className="btn" disabled={busy} onClick={() => void loadAgain()}>
            Load it again
          </button>
        </div>
      )}
      {problem?.kind === 'po' && (
        <div className="org-box" role="alert">
          <p className="org-note">
            {hasPo(draft.poNumber) ? draft.poNumber : 'That PO number'} is already on a purchase from {nameOf(draft.supplier)}. What you typed is kept while you look.
          </p>
          <button type="button" className="btn" onClick={() => onOpen(problem.id)}>
            Open it
          </button>
        </div>
      )}
      {problem?.kind === 'supplier' && (
        <div className="org-box" role="alert">
          <p className="org-note">There is already a supplier called {nameOf(problem.id)}.</p>
          {renaming === null && (
            <button type="button" className="btn" onClick={() => (setProblem(null), keep({ ...kept, draft: { ...draft, supplier: problem.id, newSupplier: '' } }))}>
              Use that supplier
            </button>
          )}
        </div>
      )}
      {problem?.kind === 'slip' && (
        <div className="org-box" role="alert">
          <p className="org-note">{recordedWords(problem.recorded)}</p>
          <button type="button" className="btn" onClick={() => onOpen(problem.recorded.purchase)}>
            Open it
          </button>
          {purchase !== null && renaming === null && (
            <>
              <label className="org-field">
                <span className="org-field__label">Why record it anyway</span>
                <input className="org-input" type="text" value={reason} maxLength={200} onChange={(e) => setReason(e.target.value)} placeholder="The supplier used the number twice" />
                <MoneyNote show={looksLikeMoney(reason)} />
              </label>
              <button type="button" className="btn" disabled={busy || reason.trim() === ''} onClick={() => void save(reason.trim())}>
                Record anyway
              </button>
            </>
          )}
        </div>
      )}

      <div className="org-actions">
        <button type="submit" className="btn btn-main" disabled={busy || (purchase !== null && sameFields(draft, kept.base))}>
          {purchase === null ? 'Add the purchase' : 'Save'}
        </button>
        <button type="button" className="btn" onClick={cancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}
