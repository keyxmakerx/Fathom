// The documents printed one at a time: a purchase order, a packing slip and a write-off record (step 3). Each is
// words only, worked out here and drawn by `DocumentPage.tsx` as React text. A page break needs measured
// heights, so `paginateDocument` takes them.

import type { FullPurchase, Purchase, ReceiverLine, Slip, SlipContents } from '../api/purchases';
import { CONDITION_WORDS, dayWords, hasPo, moneyWords, sumAmounts, supplierWords, timesQuantity } from '../components/purchases/model';
import { findNode, type Document } from '../document/model';
import { OFF_REASON_LABEL, PART_LABEL, WIPED_LABEL, itemTitle, type StockItemView } from '../document/stock';

/** Text; lines one under another, the first the main one; or serials, each kept whole where it fits. */
export type DocumentCell = string | { lines: readonly string[] } | { serials: readonly string[] };

export interface DocumentColumn {
  head: string;
  /** Percent; a sheet's columns sum to 100. */
  width: number;
  num?: boolean;
}

export interface DocumentRow {
  cells: DocumentCell[];
  total?: boolean;
}

export interface DocumentFact {
  label: string;
  value: string;
  /** Takes the whole width, as a note does. */
  wide?: boolean;
}

export interface DocumentSheet {
  kind: 'document';
  section: 'document';
  heading: { title: string; detail: string };
  title: string;
  /** "Draft", "Void": boxed beside the title, on every page. */
  marks: string[];
  /** For what goes outside; `null` leaves it off. */
  organisation: string | null;
  facts: DocumentFact[];
  columns: DocumentColumn[];
  rows: DocumentRow[];
  notes: string[];
}

const sheet = (s: Omit<DocumentSheet, 'kind' | 'section' | 'heading'>): DocumentSheet => ({ kind: 'document', section: 'document', heading: { title: s.title, detail: '' }, ...s });

/** Facts with nothing to say are left off. */
const said = (facts: [string, string][]): DocumentFact[] => facts.filter(([, value]) => value !== '').map(([label, value]) => ({ label, value }));

const listed = (words: readonly string[]): string => (words.length < 2 ? (words[0] ?? '') : `${words.slice(0, -1).join(', ')} and ${words[words.length - 1]}`);

// ---------------------------------------------------------------------------
// The purchase order

export function orderDocument(p: FullPurchase, organisation: string): DocumentSheet {
  const byCurrency = new Map<string, string[]>();
  const leftOut: string[] = [];
  const rows: DocumentRow[] = p.lines.map((l) => {
    const part = [l.part, l.model].filter((x, i, all) => x !== '' && all.indexOf(x) === i);
    const total = l.price && l.quantity !== null ? timesQuantity(l.price.amount, l.quantity) : null;
    if (l.price && total !== null) byCurrency.set(l.price.currency, [...(byCurrency.get(l.price.currency) ?? []), total]);
    else leftOut.push(l.number !== '' ? `line ${l.number}` : `the line for ${part[0] ?? l.description}`);
    return {
      cells: [
        l.number,
        { lines: part },
        l.description,
        CONDITION_WORDS[l.condition],
        l.quantity === null ? 'Not known' : String(l.quantity),
        l.price ? moneyWords(l.price.amount, l.price.currency) : 'Not known',
        l.price && total !== null ? moneyWords(total, l.price.currency) : 'Not known',
      ],
    };
  });
  const totals = [...byCurrency].map(([currency, amounts]) => {
    const sum = sumAmounts(amounts);
    return sum === null ? 'Not known' : moneyWords(sum, currency);
  });
  if (p.lines.length > 0) {
    for (const words of totals.length > 0 ? totals : ['Not known']) rows.push({ cells: ['', '', '', '', '', 'Total', words], total: true });
  }
  const notes: string[] = [];
  if (p.lines.length === 0) notes.push('No lines on this order.');
  else if (leftOut.length > 0 && totals.length > 0) notes.push(`The total leaves out ${listed(leftOut)}, which ${leftOut.length === 1 ? 'is' : 'are'} not known.`);
  const po = hasPo(p.poNumber) ? p.poNumber : '';
  return sheet({
    title: po === '' ? 'Purchase order' : `Purchase order ${po}`,
    marks: [...(po === '' ? ['Draft'] : []), ...(p.state === 'voided' ? ['Void'] : [])],
    organisation,
    facts: said([
      ['Supplier', supplierWords(p)],
      ['Deliver to', p.deliverTo],
      ['For use at', [...new Set(p.lines.map((l) => l.useAt).filter((x) => x !== ''))].join(', ')],
      ['Date', dayWords(p.orderedOn)],
      ['Contact', p.contact],
      ['Supplier order', p.supplierOrder],
      ['Due', dayWords(p.dueOn)],
      ['Reference', p.reference],
    ]),
    columns: [
      { head: 'Line', width: 7 },
      { head: 'Part', width: 19 },
      { head: 'Description', width: 20 },
      { head: 'Condition', width: 14 },
      { head: 'Quantity', width: 11, num: true },
      { head: 'Each', width: 14, num: true },
      { head: 'Total', width: 15, num: true },
    ],
    rows,
    notes,
  });
}

// ---------------------------------------------------------------------------
// The packing slip. No price can be passed in: a priced line is refused by its type.

export type SlipSourceLine = Pick<ReceiverLine, 'id' | 'number' | 'part' | 'model' | 'description' | 'condition' | 'owed'> & { price?: never };

export interface SlipSource {
  state: Purchase['state'];
  poNumber: string;
  supplier: Purchase['supplier'];
  typedSupplier: string | null;
  lines: readonly SlipSourceLine[];
}

/** A receiver's words of either kind of purchase, taken one by one so nothing else comes with them. */
export function slipSource(p: Purchase): SlipSource {
  const lines: readonly ReceiverLine[] = p.lines;
  return {
    state: p.state,
    poNumber: p.poNumber,
    supplier: p.supplier,
    typedSupplier: p.typedSupplier,
    lines: lines.map(({ id, number, part, model, description, condition, owed }) => ({ id, number, part, model, description, condition, owed })),
  };
}

/** How many serials a row holds before the line goes on to another, so that a row never outgrows a page. */
export const SERIALS_PER_ROW = 12;

export function slipDocument(p: SlipSource, slip: Slip, held: SlipContents, organisation: string, receivedBy: string | null): DocumentSheet {
  const rows: DocumentRow[] = [];
  for (const l of p.lines) {
    const units = held.units.filter((u) => u.line === l.id);
    const back = held.backorders.find((b) => b.line === l.id)?.count;
    if (units.length === 0 && back === undefined) continue;
    const serials = units.map((u) => u.serial).filter((s) => s !== '');
    const bare = units.length - serials.length;
    if (serials.length > 0 && bare > 0) serials.push(`${bare} with no serial`);
    const owed = l.owed === null ? null : Math.max(0, l.owed);
    const toCome = owed === null ? (back === undefined ? 'Not known' : String(back)) : String(owed);
    const names = [l.part, l.model, l.description].filter((x, i, all) => x !== '' && all.indexOf(x) === i);
    rows.push({
      cells: [
        l.number,
        { lines: names },
        CONDITION_WORDS[l.condition],
        String(units.length),
        serials.length > 0 ? { serials: serials.slice(0, SERIALS_PER_ROW) } : units.length > 0 ? 'No serial' : '',
        { lines: [toCome, ...(owed !== null && back !== undefined && back !== owed ? [`Slip said ${back}`] : [])] },
      ],
    });
    for (let at = SERIALS_PER_ROW; at < serials.length; at += SERIALS_PER_ROW) {
      rows.push({ cells: [l.number, { lines: [names[0] ?? '', 'continued'] }, '', '', { serials: serials.slice(at, at + SERIALS_PER_ROW) }, ''] });
    }
  }
  const po = hasPo(p.poNumber) ? p.poNumber : 'No PO yet';
  return sheet({
    title: slip.number === '' ? 'Packing slip' : `Packing slip ${slip.number}`,
    marks: slip.voidedAt !== null || p.state === 'voided' ? ['Void'] : [],
    organisation,
    facts: said([
      ['Slip number', slip.number === '' ? 'Not on the box' : slip.number],
      ['Supplier', supplierWords(p)],
      ['PO number', po],
      ['Shipped', dayWords(slip.shippedOn)],
      ['Received', dayWords(slip.receivedOn)],
      ['Carrier', slip.carrier],
      ['Received by', receivedBy ?? ''],
    ]),
    columns: [
      { head: 'Line', width: 7 },
      { head: 'Part', width: 24 },
      { head: 'Condition', width: 14 },
      { head: 'Count', width: 8, num: true },
      { head: 'Serials', width: 34 },
      { head: 'Still to come', width: 13, num: true },
    ],
    rows,
    notes: rows.length === 0 ? ['No items on this slip.'] : [],
  });
}

// ---------------------------------------------------------------------------
// The write-off record

/** Who last marked the item written off and when (unix milliseconds), from the design's own provenance. */
export function writtenOffBy(doc: Document, itemId: string): { account: string; at: number } | null {
  const prov = findNode(doc, itemId)?.fields['StockItem.state']?.prov;
  const record = prov === undefined ? undefined : doc.provenance.find((p) => p.id === prov);
  return record ? { account: record.assertedBy, at: record.assertedAt } : null;
}

/** A design's print: the organisation's name is left off, as on the others. */
export function writeOffDocument(item: StockItemView, who: string | null, day: string | null): DocumentSheet {
  const title = itemTitle(item);
  const fact = (label: string, value: string, wide?: boolean): DocumentFact => ({ label, value, ...(wide ? { wide } : {}) });
  return sheet({
    title: 'Write-off record',
    marks: [],
    organisation: null,
    facts: [
      fact('Item', title),
      ...(item.model !== null && item.model !== title ? [fact('Model', item.model)] : []),
      fact('Kind', PART_LABEL[item.part]),
      ...(item.count > 1 ? [fact('How many', String(item.count))] : []),
      fact('Serial', item.serial ?? 'No serial'),
      fact('Reason', item.offReason === null ? 'No reason recorded' : OFF_REASON_LABEL[item.offReason]),
      fact('Data wiped', item.wiped === null ? 'Not said' : WIPED_LABEL[item.wiped]),
      fact('Written off', day === null ? 'Not recorded' : dayWords(day)),
      fact('By', who ?? 'Name not known on this computer'),
      fact('Note', item.note ?? 'None', true),
    ],
    columns: [],
    rows: [],
    notes: [],
  });
}

// ---------------------------------------------------------------------------
// Page breaks

export interface DocumentHeights {
  /** The title and facts, on the first page. */
  head: number;
  /** The short heading of each page after it. */
  cont: number;
  thead: number;
  rows: readonly number[];
  /** What is said under the table. */
  tail: number;
}

export interface DocumentPageRows {
  /** Indices of the sheet's rows on this page; the table's head is repeated wherever there are any. */
  rows: number[];
  tail: boolean;
}

export function paginateDocument(h: DocumentHeights, capacity: number): DocumentPageRows[] {
  const pages: DocumentPageRows[] = [{ rows: [], tail: false }];
  let used = h.head;
  let page = pages[0]!;
  const next = () => {
    pages.push((page = { rows: [], tail: false }));
    used = h.cont;
  };
  h.rows.forEach((height, i) => {
    const cost = () => height + (page.rows.length === 0 ? h.thead : 0);
    // A row too tall for an empty page is put on it all the same, never skipped.
    if (used + cost() > capacity && (page.rows.length > 0 || pages.length === 1)) next();
    used += cost();
    page.rows.push(i);
  });
  if (used + h.tail > capacity && h.tail > 0) next();
  page.tail = h.tail > 0;
  return pages;
}
