// "Paste the lines" (ADR-0111 decisions 3.7 and 5): rows of a supplier's spreadsheet worked into
// the slip being typed. Pure. Inventory's paste reader parses the text and runs it through the
// redaction gate; only the columns, the matching and what is left out are here. Nothing is read
// from a column its heading does not name, and whatever is not read is said.

import type { Condition, ReceiverLine } from '../../api/purchases';
import { parseTable } from '../inventory/paste';
import { looksLikeMoney } from './model';
import { boxes, itemIsEmpty, MAX_SLIP_UNITS, newItem, newTally, serialsOf, wasRedacted, type Item, type SlipDraft, type Tally } from './receiving';

export type Field = 'line' | 'part' | 'model' | 'description' | 'condition' | 'shipped' | 'backorder' | 'serial';

export const FIELD_WORDS: Record<Field, string> = {
  line: 'line number',
  part: 'part number',
  model: 'model',
  description: 'description',
  condition: 'condition',
  shipped: 'shipped',
  backorder: 'to come',
  serial: 'serials',
};

const HEADINGS: Record<Field, readonly string[]> = {
  line: ['line', 'line no', 'line number', 'line #', 'ln', 'po line', 'po line number', 'order line'],
  part: ['part', 'part no', 'part number', 'part #', 'pn', 'p/n', 'sku', 'mpn', 'product code', 'item code', 'manufacturer part number', 'mfr part number'],
  model: ['model', 'model number', 'model no'],
  description: ['description', 'item description', 'product description', 'desc'],
  condition: ['condition', 'cond'],
  shipped: ['shipped', 'qty shipped', 'quantity shipped', 'shipped qty', 'shipped quantity', 'ship qty', 'qty ship', 'delivered', 'qty delivered', 'delivered qty', 'this shipment'],
  backorder: ['back order', 'back ordered', 'backorder', 'backordered', 'back order qty', 'qty back ordered', 'qty backordered', 'backorder qty', 'b/o', 'bo', 'to follow', 'to come'],
  serial: ['serial', 'serials', 'serial no', 'serial nos', 'serial number', 'serial numbers', 'serial #', 's/n', 'sn'],
};
/** A bare quantity is what shipped, unless another column says so. */
const BARE_QUANTITY = ['qty', 'quantity'];

const key = (heading: string) => heading.toLowerCase().replace(/\(s\)/g, 's').replace(/[.:_()-]+/g, ' ').replace(/\s+/g, ' ').trim();

function fieldOf(heading: string): Field | 'quantity' | null {
  const k = key(heading);
  if (BARE_QUANTITY.includes(k)) return 'quantity';
  // "Serial 1", "Serial 2".
  const unnumbered = k.replace(/ ?\d+$/, '');
  for (const [field, names] of Object.entries(HEADINGS) as [Field, readonly string[]][]) {
    if (names.includes(k) || (field === 'serial' && names.includes(unnumbered))) return field;
  }
  return null;
}

export interface PastedTable {
  /** The row of headings, then the rows under it. */
  table: string[][];
  /** Lines above the headings, which are not read. */
  above: number;
}

/** The table from its row of headings on; `null` when no row names two columns, one of them
 * saying what an item is. A slip often prints an address above the table. */
export function readTable(text: string): PastedTable | null {
  const lines = text.replace(/\r\n?/g, '\n').split('\n');
  for (let i = 0; i < lines.length; i += 1) {
    const found = new Set((parseTable(lines[i]!)[0] ?? []).map(fieldOf));
    found.delete(null);
    if (found.size < 2 || !(['part', 'model', 'description', 'line'] as const).some((f) => found.has(f))) continue;
    return { table: parseTable(lines.slice(i).join('\n')), above: lines.slice(0, i).filter((l) => l.trim() !== '').length };
  }
  return null;
}

export interface Change {
  /** An order line, or an item not on the order (`item` is one already typed). */
  at: { line: ReceiverLine } | { item: Item | null };
  words: { number: string; part: string; model: string; description: string; condition: Condition };
  /** `null` leaves what is typed alone. */
  count: string | null;
  serials: string[] | null;
  toCome: string | null;
  rows: number[];
  /** What is typed and will be replaced, and anything else to know about it. */
  notes: string[];
}

export interface Plan {
  /** Which headings were read, and as what. */
  read: { heading: string; field: Field }[];
  changes: Change[];
  /** Columns, rows and cells that are not brought in, and why. */
  left: string[];
}

const LIMITS = { line: 20, part: 80, model: 80, description: 200 } as const;
const MONEY_HEADING = /price|cost|amount|value|total|charge|gross|\b(vat|tax|rate|net|each|gbp|usd|eur)\b|[£$€¥]/i;
const KEY_HEADING = /licen[cs]e|\bkeys?\b|activation|entitlement/i;
const TOTAL_ROW = /^(grand |sub[ -]?)?totals?\b/i;
const MAX_TO_COME = 100_000;

const tidy = (cell: string | undefined) => (cell ?? '').replace(/[\p{Cc}\p{Cf}]/gu, '').trim();
const same = (s: string) => s.trim().toUpperCase();
const lineNumber = (s: string) => same(s).replace(/^0+(?=\d)/, '');

function whole(cell: string, max: number): number | null {
  const m = /^(\d{1,3}(?:,\d{3})+|\d{1,6})(?:\.0+)?(?:\s*(?:ea|each|pcs?|units?))?$/i.exec(cell);
  const n = m ? Number(m[1]!.replace(/,/g, '')) : NaN;
  return n <= max ? n : null;
}

const conditionOf = (cell: string): Condition | null => {
  const k = cell.toLowerCase().replace(/\.$/, '');
  if (k === '' || k === 'new') return k as Condition;
  if (k === 'used') return 'used';
  return k === 'refurbished' || k === 'refurb' ? 'refurbished' : null;
};

interface Row {
  n: number;
  words: Change['words'];
  shipped: number | null;
  toCome: number | null;
  serials: string[];
}

interface Columns {
  read: Plan['read'];
  at: Partial<Record<Field, number[]>>;
  left: string[];
}

function columnsOf(headings: readonly string[], shownHeadings: readonly string[], rows: readonly string[][]): Columns {
  const fields = headings.map(fieldOf);
  const shipped = fields.includes('shipped');
  const out: Columns = { read: [], at: {}, left: [] };
  const width = Math.max(headings.length, ...rows.map((r) => r.length));
  for (let i = 0; i < width; i += 1) {
    const heading = tidy(headings[i]);
    const shown = tidy(shownHeadings[i]);
    let field = fields[i] ?? null;
    if (field === 'quantity') field = shipped ? null : 'shipped';
    if (field !== null) {
      const held = out.at[field];
      if (!held || field === 'serial') {
        out.at[field] = [...(held ?? []), i];
        out.read.push({ heading, field });
      } else out.left.push(`The column “${shown}” was not read: there is already a column for ${FIELD_WORDS[field]}.`);
    } else if (KEY_HEADING.test(heading)) out.left.push(`The column “${shown}” was not read. A licence key is not a serial, and Purchases does not keep one.`);
    else if (MONEY_HEADING.test(heading)) out.left.push(`The column “${shown}” was not read: it holds money, and pasting never keeps a price.`);
    else if (heading !== '') out.left.push(`The column “${shown}” was not read.`);
    else if (rows.some((r) => tidy(r[i]) !== '')) out.left.push('A column with no heading was not read.');
  }
  return out;
}

/** One row's words and numbers, with what could not be read said into `left`. */
function rowOf(cells: readonly string[], n: number, columns: Columns, left: string[]): Row {
  const cell = (f: Field) => tidy(cells[columns.at[f]?.[0] ?? -1]);
  const say = (words: string) => left.push(`Row ${n}: ${words}`);

  const text = (f: keyof typeof LIMITS): string => {
    const v = cell(f);
    const what = `the ${FIELD_WORDS[f]}`;
    let why = '';
    if (f !== 'description' && wasRedacted(v)) why = 'reads like a password or key';
    else if (f !== 'line' && looksLikeMoney(v)) why = 'looks as if it holds a price';
    else if (v.length > LIMITS[f]) why = `is longer than ${LIMITS[f]} characters`;
    if (why !== '') say(`${what} ${why}, so it was left out.`);
    return why === '' ? v : '';
  };
  const words = { number: text('line'), part: text('part'), model: text('model'), description: text('description'), condition: '' as Condition };
  const condition = conditionOf(cell('condition'));
  if (condition === null) say(`the condition “${cell('condition')}” is not New, Refurbished or Used, so it was left out.`);
  else words.condition = condition;

  const count = (f: 'shipped' | 'backorder', max: number): number | null => {
    const v = cell(f);
    if (v === '') return null;
    const got = whole(v, max);
    if (got === null) say(`the ${f === 'shipped' ? 'shipped' : 'back-order'} count could not be read, so it was left out.`);
    return got;
  };

  const serials: string[] = [];
  for (const i of columns.at.serial ?? []) {
    const got = serialsOf(tidy(cells[i]));
    if (got.dropped > 0) say('something in the serials reads like a password or key, so it was left out.');
    for (const s of got.serials) {
      if (looksLikeMoney(s)) say('something in the serials looks like a price, so it was left out.');
      else if (s.length > 64) say('something in the serials is longer than 64 characters, so it was left out.');
      else if (!/\d/.test(s)) say(`“${s}” has no digit in it, so it was not read as a serial.`);
      else serials.push(s);
    }
  }
  return { n, words, shipped: count('shipped', MAX_SLIP_UNITS), toCome: count('backorder', MAX_TO_COME), serials };
}

const lineKey = (l: ReceiverLine) => same(l.part || l.model);
const listed = (words: readonly string[]) => (words.length < 2 ? words.join('') : `${words.slice(0, -1).join(', ')} and ${words.at(-1)}`);

/** The line a row is for: `'item'` when it is for none, or why it cannot be placed. */
function place(row: Row, lines: readonly ReceiverLine[], notes: string[]): ReceiverLine | 'item' | { why: string } {
  const { part, model, description, number } = row.words;
  const keys = [part, model].filter((x) => x !== '').map(same);
  const num = lineNumber(number);
  const sameNumber = num === '' ? [] : lines.filter((l) => lineNumber(l.number) === num);
  if (keys.length === 0) {
    if (sameNumber.length > 0) return { why: `it has no part number, so it was not matched to line ${number}.` };
    return description === '' ? { why: 'it has no part number or description.' } : 'item';
  }
  const named = part || model;
  const samePart = lines.filter((l) => keys.includes(lineKey(l)));
  const both = samePart.filter((l) => sameNumber.includes(l));
  if (both.length === 1) return both[0]!;
  if (both.length === 0 && samePart.length === 1) {
    const l = samePart[0]!;
    if (num !== '') notes.push(`Matched by part number: the paste says line ${number}, the order ${l.number === '' ? 'gives no number' : `says line ${l.number}`}.`);
    return l;
  }
  if (samePart.length > 1) {
    const numbers = samePart.map((l) => l.number).filter((x) => x !== '');
    return { why: `${named} is on ${numbers.length === samePart.length ? `lines ${listed(numbers)}` : `${samePart.length} lines`} and the row does not say which.` };
  }
  if (sameNumber.length > 0) notes.push(`Line ${number} on the order is another part.`);
  return 'item';
}

const serialList = (t: Tally) => serialsOf(t.serials).serials;

/** What is typed that a change would replace. */
function replaced(t: Tally, change: Pick<Change, 'count' | 'serials' | 'toCome'>): string[] {
  const out: string[] = [];
  const typed = t.count.trim();
  if (typed !== '' && change.count !== null && change.count !== typed) out.push(`Replaces the count you typed, ${typed}.`);
  if (typed !== '' && change.count === null && change.serials !== null) out.push(`The count you typed, ${typed}, stays.`);
  const serials = serialList(t);
  if (serials.length > 0 && change.serials !== null && change.serials.join(' ') !== serials.join(' ')) {
    out.push(`Replaces the ${serials.length === 1 ? 'serial' : `${serials.length} serials`} already there: ${serials.join(', ')}.`);
  }
  const toCome = t.toCome.trim();
  if (toCome !== '' && change.toCome !== null && change.toCome !== toCome) out.push(`Replaces the ${toCome} you typed as still to come.`);
  return out;
}

const itemKey = (w: { number: string; part: string; model: string; description: string }) =>
  [lineNumber(w.number), same(w.part), same(w.model), w.part === '' && w.model === '' ? same(w.description) : ''].join('\u0000');

/**
 * What pasting would do to `draft`. `headings` is the row of headings as copied and `clean` is the
 * whole table after the gate; `skip` holds the rows of `clean` the person has not ticked. Row 1 is
 * the headings. `lines` is empty on a slip that starts a purchase.
 */
export function planSlip(headings: readonly string[], clean: readonly string[][], above: number, skip: ReadonlySet<number>, draft: SlipDraft, lines: readonly ReceiverLine[]): Plan {
  const rows = clean.slice(1);
  const columns = columnsOf(headings, clean[0] ?? [], rows);
  const left = [...columns.left];
  if (above > 0) left.unshift(above === 1 ? 'The line above the headings was not read.' : `The ${above} lines above the headings were not read.`);

  const groups = new Map<string, { at: Change['at']; rows: Row[]; notes: string[] }>();
  rows.forEach((cells, i) => {
    const n = i + 2;
    if (skip.has(i + 1)) return void left.push(`Row ${n}: not ticked, so it was not brought in.`);
    if (cells.some((c) => TOTAL_ROW.test(tidy(c)))) return void left.push(`Row ${n}: it looks like a total, so it was not brought in.`);
    const row = rowOf(cells, n, columns, left);
    const notes: string[] = [];
    const at = place(row, lines, notes);
    if (typeof at === 'object' && 'why' in at) return void left.push(`Row ${n}: ${at.why}`);
    if (row.shipped === null && row.toCome === null && row.serials.length === 0) return void left.push(`Row ${n}: it gives no shipped count, back order or serial, so it was not brought in.`);
    if (at === 'item' && (row.shipped ?? row.serials.length) === 0 && !row.toCome) return void left.push(`Row ${n}: nothing came and nothing is to come.`);
    const id = at === 'item' ? `item:${itemKey(row.words)}` : `line:${at.id}`;
    let group = groups.get(id);
    if (!group) {
      const typed = at === 'item' ? (draft.items.find((d) => !itemIsEmpty(d) && itemKey(d) === itemKey(row.words)) ?? null) : null;
      group = { at: at === 'item' ? { item: typed } : { line: at }, rows: [], notes: [] };
      groups.set(id, group);
    }
    group.rows.push(row);
    group.notes.push(...notes);
    if (at !== 'item' && row.words.condition !== '' && row.words.condition !== at.condition) {
      group.notes.push(`The paste says ${row.words.condition}. A line's condition comes from the order, which ${at.condition === '' ? 'does not say' : `says ${at.condition}`}.`);
    }
  });

  const changes: Change[] = [...groups.values()].map(({ at, rows: held, notes }) => {
    // A count said on any row is the count; rows that only add serials do not add to it.
    const counted = held.flatMap((r) => (r.shipped === null ? [] : [r.shipped]));
    const serials = held.flatMap((r) => r.serials);
    const toCome = held.flatMap((r) => (r.toCome === null ? [] : [r.toCome]));
    const item = 'item' in at;
    const sum = counted.reduce((a, b) => a + b, 0);
    const change = {
      count: counted.length > 0 ? String(sum) : null,
      serials: serials.length > 0 ? serials : null,
      toCome: toCome.length > 0 ? String(Math.max(...toCome)) : null,
    };
    const typed: Tally | null = 'line' in at ? (draft.lines[at.line.id] ?? null) : at.item;
    const { count } = boxes(changed(typed ?? newTally(), change));
    if (serials.length > 0 && count !== null && count !== serials.length) notes.push(`${serials.length} ${serials.length === 1 ? 'serial' : 'serials'} for a count of ${count}.`);
    const words = held[0]!.words;
    return {
      at,
      words: item ? { ...words, description: held.map((r) => r.words.description).find(Boolean) ?? '' } : words,
      ...change,
      rows: held.map((r) => r.n),
      notes: [...new Set([...(typed ? replaced(typed, change) : []), ...notes])],
    };
  });
  return { read: columns.read, changes, left };
}

/** The tally with a change's numbers. Lines with something to look at are opened. */
function changed<T extends Tally>(t: T, c: Pick<Change, 'count' | 'serials' | 'toCome'>): T {
  const next = { ...t, count: c.count ?? t.count, serials: c.serials === null ? t.serials : c.serials.join('\n'), toCome: c.toCome ?? t.toCome };
  const b = boxes(next);
  return { ...next, open: b.serials.length > 0 && (b.missing > 0 || b.extra.length > 0) ? true : next.open };
}

/** The draft's lines and items after the person confirms. */
export function applyPlan(draft: SlipDraft, plan: Plan): Pick<SlipDraft, 'lines' | 'items'> {
  const lines = { ...draft.lines };
  let items = [...draft.items];
  let last = Math.max(0, ...items.map((i) => Number(i.key)));
  const added: Item[] = [];
  for (const c of plan.changes) {
    if ('line' in c.at) lines[c.at.line.id] = changed(lines[c.at.line.id] ?? newTally(), c);
    else if (c.at.item) {
      const at = c.at.item.key;
      items = items.map((i) => (i.key === at ? changed(i, c) : i));
    } else added.push(changed({ ...newItem(String((last += 1))), ...c.words }, c));
  }
  // The empty item a new form holds gives way to what was pasted.
  if (added.length > 0) items = [...items.filter((i) => !itemIsEmpty(i)), ...added];
  return { lines, items };
}
