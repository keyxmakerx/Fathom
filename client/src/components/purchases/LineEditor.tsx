// A line and its price. The two are saved apart (decision 3.3); once the line is saved a second
// try sends the price alone, so a refused price never adds the line twice.

import { useEffect, useRef, useState, type FormEvent } from 'react';

import { addLine, changeLine, fetchPurchase, setPrice, type Answered, type Condition, type FullPurchase, type LineInput, type Purchase } from '../../api/purchases';
import { amountTyped, looksLikeMoney, rebase, sameFields } from './model';
import type { PurchasesMemory } from './memory';
import { MoneyNote, problemOf, refusalWords, Words } from './problems';

export interface LineDraft {
  number: string;
  part: string;
  model: string;
  description: string;
  quantity: string;
  condition: string;
  useAt: string;
  note: string;
  amount: string;
  currency: string;
}

interface Kept {
  /** `null` until the line is on the purchase. */
  line: string | null;
  draft: LineDraft;
  base: LineDraft;
  version: number;
  priceVersion: number;
}

const FIELD_WORDS: Record<keyof LineDraft, string> = {
  number: 'Line number',
  part: 'Part number',
  model: 'Model',
  description: 'Description',
  quantity: 'Ordered',
  condition: 'Condition',
  useAt: 'For use at',
  note: 'Note',
  amount: 'Price each',
  currency: 'Currency',
};

export function lineDraft(p: FullPurchase, line: string | null): LineDraft {
  const l = p.lines.find((x) => x.id === line);
  // A new line starts in the currency the others use, when they use one.
  const currencies = [...new Set(p.lines.flatMap((x) => (x.price ? [x.price.currency] : [])))];
  return {
    number: l?.number ?? '',
    part: l?.part ?? '',
    model: l?.model ?? '',
    description: l?.description ?? '',
    quantity: l?.quantity != null ? String(l.quantity) : '',
    condition: l?.condition ?? '',
    useAt: l?.useAt ?? '',
    note: l?.note ?? '',
    amount: l?.price?.amount ?? '',
    currency: l?.price?.currency ?? (currencies.length === 1 ? currencies[0]! : ''),
  };
}

const lineFields = ({ amount: _a, currency: _c, ...words }: LineDraft) => words;

export interface LineEditorProps {
  organisation: string;
  purchase: FullPurchase;
  /** The line to change, or `null` for a new one. */
  line: string | null;
  memory: PurchasesMemory;
  /** The purchase as last answered, whether or not the form is done. */
  onAnswered: (answer: Answered<Purchase>) => void;
  onDone: () => void;
}

export function LineEditor({ organisation, purchase, line, memory, onAnswered, onDone }: LineEditorProps) {
  const key = `line:${purchase.id}:${line ?? 'new'}`;
  const [kept, setKept] = useState<Kept>(() => {
    const held = memory.drafts.get(key) as Kept | undefined;
    const fresh = lineDraft(purchase, line);
    return held ?? { line, draft: fresh, base: fresh, version: purchase.version, priceVersion: purchase.priceVersion };
  });
  const { draft } = kept;
  const [busy, setBusy] = useState(false);
  const [words, setWords] = useState<string | null>(null);
  const [also, setAlso] = useState<string | null>(null);
  const [moved, setMoved] = useState(false);
  const box = useRef<HTMLFormElement>(null);
  // Braces: scrollIntoView returns a Promise in newer browsers, and React would call it as the cleanup.
  useEffect(() => {
    box.current?.scrollIntoView({ block: 'nearest' });
  }, []);

  function keep(next: Kept) {
    memory.drafts.set(key, next);
    setKept(next);
  }
  const set = (field: keyof LineDraft, value: string) => keep({ ...kept, draft: { ...draft, [field]: value } });

  const adding = kept.line === null;

  async function save() {
    setWords(null);
    setAlso(null);
    setMoved(false);
    const linesChanged = adding || !sameFields(lineFields(draft), lineFields(kept.base));
    const amount = draft.amount.trim();
    const currency = draft.currency.trim().toUpperCase();
    const priceChanged = amount !== kept.base.amount || (amount !== '' && currency !== kept.base.currency);
    let price: string | null = null;
    if (priceChanged) {
      if (amount === '') return setWords('A price can be changed but not removed.');
      price = amountTyped(amount);
      if (price === null) return setWords('The price each should be a number, such as 1150.00.');
      if (!/^[A-Z]{3}$/.test(currency)) return setWords('Give the currency as three letters, such as GBP.');
    }
    const quantity = Number(draft.quantity.trim());
    if (linesChanged) {
      if (!/^\d+$/.test(draft.quantity.trim()) || quantity < 1 || quantity > 100_000) return setWords('Ordered should be a whole number from 1 to 100,000.');
      if (draft.part.trim() === '' && draft.model.trim() === '' && draft.description.trim() === '') return setWords('Give a part number, a model or a description.');
    }
    setBusy(true);
    let now = kept;
    try {
      if (linesChanged) {
        const input: LineInput = {
          number: draft.number,
          part: draft.part,
          model: draft.model,
          description: draft.description,
          quantity,
          condition: draft.condition as Condition,
          useAt: draft.useAt,
          note: draft.note,
        };
        const answer =
          kept.line === null
            ? await addLine(organisation, purchase.id, kept.version, input)
            : await changeLine(organisation, purchase.id, kept.line, kept.version, input);
        const had = new Set(purchase.lines.map((l) => l.id));
        const saved = kept.line ?? answer.body.lines.find((l) => !had.has(l.id))?.id ?? null;
        // The words are in; only the price can still be waiting.
        now = { ...kept, line: saved, version: answer.body.version, base: { ...draft, amount: kept.base.amount, currency: kept.base.currency } };
        keep(now);
        onAnswered(answer);
      }
      if (price !== null && now.line !== null) {
        onAnswered(await setPrice(organisation, purchase.id, now.line, now.priceVersion, price, currency));
      }
      memory.drafts.delete(key);
      onDone();
    } catch (error) {
      const found = problemOf(error);
      const why = found.kind === 'moved' ? null : refusalWords(error);
      const saved = now !== kept ? 'The line was saved. The price was not. ' : '';
      setMoved(found.kind === 'moved');
      setWords(why === null ? saved || null : saved + why);
      setBusy(false);
    }
  }

  async function loadAgain() {
    setBusy(true);
    try {
      const answer = await fetchPurchase(organisation, purchase.id);
      const fresh = answer.body;
      if (fresh.kind !== 'full') throw new Error('You no longer have the access this needs.');
      const next = lineDraft(fresh, kept.line);
      const merged = rebase(kept.draft, kept.base, next);
      keep({ ...kept, draft: merged.draft, base: next, version: fresh.version, priceVersion: fresh.priceVersion });
      setMoved(false);
      setWords(null);
      setAlso(
        merged.both.length === 0
          ? 'Loaded again. What you typed is still here; save when it is right.'
          : `Loaded again. They also changed ${merged.both.map((k) => FIELD_WORDS[k]).join(', ')}; saving puts yours in its place.`,
      );
      onAnswered(answer);
    } catch (error) {
      setWords(refusalWords(error));
    }
    setBusy(false);
  }

  function cancel() {
    memory.drafts.delete(key);
    onDone();
  }

  const text = (field: keyof LineDraft, label: string, max: number, opts: { numeric?: boolean; readByReceivers?: boolean; short?: boolean } = {}) => (
    <label className={opts.short ? 'org-field purchase__short' : 'org-field'}>
      <span className="org-field__label">{label}</span>
      <input className="org-input" type="text" inputMode={opts.numeric ? 'decimal' : undefined} value={draft[field]} maxLength={max} onChange={(e) => set(field, e.target.value)} />
      <MoneyNote show={(opts.readByReceivers ?? false) && looksLikeMoney(draft[field])} />
    </label>
  );

  return (
    <form
      ref={box}
      className="org-box purchase__line-form"
      data-testid="line-form"
      noValidate
      onSubmit={(e: FormEvent) => {
        e.preventDefault();
        void save();
      }}
    >
      <strong>{adding ? 'Add a line' : 'Change the line'}</strong>
      <div className="purchase__pair">
        {text('number', 'Line number', 20, { readByReceivers: true, short: true })}
        {text('part', 'Part number', 80, { readByReceivers: true })}
        {text('model', 'Model', 80, { readByReceivers: true })}
      </div>
      {text('description', 'Description', 200, { readByReceivers: true })}
      <div className="purchase__pair">
        {text('quantity', 'Ordered', 6, { numeric: true, short: true })}
        <label className="org-field">
          <span className="org-field__label">Condition</span>
          <select className="org-input" value={draft.condition} onChange={(e) => set('condition', e.target.value)}>
            <option value="">Not said</option>
            <option value="new">New</option>
            <option value="refurbished">Refurbished</option>
            <option value="used">Used</option>
          </select>
        </label>
        {text('useAt', 'For use at', 120, { readByReceivers: true })}
      </div>
      <label className="org-field">
        <span className="org-field__label">Note</span>
        <textarea className="org-input" rows={2} value={draft.note} maxLength={500} onChange={(e) => set('note', e.target.value)} />
        <MoneyNote show={looksLikeMoney(draft.note)} />
      </label>
      <div className="purchase__pair">
        {text('amount', 'Price each', 20, { numeric: true, short: true })}
        {text('currency', 'Currency', 3, { short: true })}
      </div>

      {also && (
        <p className="org-note" role="status">
          {also}
        </p>
      )}
      <Words text={words} />
      {moved && (
        <>
          <p className="org-note" role="alert">
            Someone else changed this purchase since you opened it. What you typed is still here.
          </p>
          <div className="org-actions">
            <button type="button" className="btn" disabled={busy} onClick={() => void loadAgain()}>
              Load it again
            </button>
          </div>
        </>
      )}
      <div className="org-actions">
        <button type="submit" className="btn btn-main" disabled={busy || (!adding && sameFields(draft, kept.base))}>
          {adding ? 'Add the line' : 'Save the line'}
        </button>
        <button type="button" className="btn" onClick={cancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}
