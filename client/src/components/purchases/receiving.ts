// A packing slip being typed (ADR-0111 decisions 1.3 and 8; mockup inv-2), worked out without a
// browser: what each count and its serials come to, which model is in the box, and what is sent.
// Lines are the receiver's type: nothing here can read a price.

import type { Condition, ReceiveBody, ReceiverLine, SlipLine, StartBody } from '../../api/purchases';
import { hasPo } from './model';

export const MAX_SLIP_UNITS = 1_000;
const MAX_QUANTITY = 100_000;

/** What one line or item has on this slip. */
export interface Tally {
  /** As typed. Empty follows the boxes accounted for below. */
  count: string;
  serials: string;
  /** Boxes said to have no serial on them: that many, or all the others. */
  none: number | 'rest';
  /** The slip's own back-order count, when it prints one. */
  toCome: string;
  /** The model said to be in the box, where the words name two. */
  box: string;
  /** Whether its serials are showing; `null` until the person or a count opens them. */
  open: boolean | null;
}

/** An item the order does not have, or a line of a purchase this slip starts. */
export interface Item extends Tally {
  key: string;
  number: string;
  part: string;
  model: string;
  description: string;
  condition: Condition;
}

export interface SlipDraft {
  /** One for the life of the slip, however often it is sent. */
  receiveId: string;
  supplierName: string;
  number: string;
  noNumber: boolean;
  shippedOn: string;
  receivedOn: string;
  carrier: string;
  lines: Record<string, Tally>;
  items: Item[];
  photo: File | null;
  /** "Does it show prices?": nothing is chosen for anyone. */
  priced: boolean | null;
}

export const newTally = (): Tally => ({ count: '', serials: '', none: 0, toCome: '', box: '', open: null });

export const newItem = (key: string): Item => ({ key, number: '', part: '', model: '', description: '', condition: '', ...newTally() });

export function newSlipDraft(receiveId: string, today: string, starting: boolean): SlipDraft {
  return {
    receiveId,
    supplierName: '',
    number: '',
    noNumber: false,
    shippedOn: '',
    receivedOn: today,
    carrier: '',
    lines: {},
    items: starting ? [newItem('1')] : [],
    photo: null,
    priced: null,
  };
}

const tallied = (t: Tally) => t.count.trim() !== '' || t.serials.trim() !== '' || t.none !== 0 || t.toCome.trim() !== '';

/** Whether anything was typed that would be missed. */
export function hasContent(d: SlipDraft): boolean {
  return (
    [d.supplierName, d.number, d.shippedOn, d.carrier].some((x) => x.trim() !== '') ||
    d.photo !== null ||
    Object.values(d.lines).some(tallied) ||
    d.items.some((i) => tallied(i) || [i.number, i.part, i.model, i.description].some((x) => x.trim() !== ''))
  );
}

// ---------------------------------------------------------------------------
// Boxes and serials
// ---------------------------------------------------------------------------

/** What the redaction gate leaves where it took something out: `<word>` and the like. */
const MARKER = /<[A-Za-z][A-Za-z0-9:_-]*>/;
export const wasRedacted = (text: string): boolean => MARKER.test(text);

/** Serials as typed, pasted or scanned: one a line, or with spaces or commas between. What the
 * gate took out is left out, and counted. */
export function serialsOf(text: string): { serials: string[]; dropped: number } {
  const parts = text.split(/[\s,;]+/).filter((x) => x !== '');
  const serials = parts.filter((x) => !MARKER.test(x));
  return { serials, dropped: parts.length - serials.length };
}

export interface Boxes {
  /** How many came; `null` for a count that is not a whole number up to 1,000. */
  count: number | null;
  serials: string[];
  /** Serials past the count: they are not recorded. */
  extra: string[];
  /** Boxes said to have no serial. */
  none: number;
  /** Boxes with neither. */
  missing: number;
  /** Things the gate took out of the serials. */
  dropped: number;
}

export function boxes(t: Tally): Boxes {
  const { serials, dropped } = serialsOf(t.serials);
  const typed = t.count.trim();
  let count: number | null;
  if (typed === '') count = serials.length + (t.none === 'rest' ? 0 : t.none);
  else count = /^\d{1,4}$/.test(typed) && Number(typed) <= MAX_SLIP_UNITS ? Number(typed) : null;
  const room = Math.max(0, (count ?? 0) - serials.length);
  const none = t.none === 'rest' ? room : Math.min(t.none, room);
  return { count, serials, extra: count === null ? [] : serials.slice(count), none, missing: room - none, dropped };
}

export interface SerialState {
  words: string;
  tone: 'ok' | 'short' | 'muted';
}

/** The Serials column. */
export function serialState(b: Boxes): SerialState {
  const n = b.count ?? 0;
  const s = b.serials.length;
  if (b.count === null || (n === 0 && s === 0)) return { words: '', tone: 'muted' };
  if (b.extra.length > 0) return { words: `${s} for ${n}`, tone: 'short' };
  if (s === n) return { words: `${n} of ${n}`, tone: 'ok' };
  if (b.missing === 0) return s === 0 ? { words: 'Counted, no serials', tone: 'muted' } : { words: `${s} of ${n}`, tone: 'muted' };
  return { words: `${s} of ${n}`, tone: 'short' };
}

/** What to say beside the box: a warning, never a refusal. */
export function serialHints(b: Boxes): string[] {
  const out: string[] = [];
  if (b.extra.length > 0) {
    out.push(`More serials than boxes. The count is what is recorded, so ${b.extra.join(', ')} ${b.extra.length === 1 ? 'is' : 'are'} left off. Change the count if more came.`);
  } else if (b.missing > 0) {
    out.push(`${b.missing} more to add, or say ${b.missing === 1 ? 'it is' : 'they are'} not on the box.`);
  }
  if (b.none > 0 && b.serials.length > 0) out.push(`${b.none} with no serial on the box.`);
  const seen = new Set<string>();
  const twice = new Set<string>();
  for (const x of b.serials) {
    const k = x.toUpperCase();
    if (seen.has(k)) twice.add(x);
    seen.add(k);
  }
  if (twice.size > 0) out.push(`${[...twice].join(', ')} ${twice.size === 1 ? 'is' : 'are'} there twice.`);
  if (b.dropped > 0) out.push('Something that reads like a password or key is left out.');
  return out;
}

// ---------------------------------------------------------------------------
// Which model is in the box
// ---------------------------------------------------------------------------

export interface Words {
  part: string;
  model: string;
  description: string;
}

type Source = 'part' | 'model' | 'description';

export interface Choice {
  name: string;
  from: Source[];
}

const compact = (s: string) => s.toUpperCase().replace(/[^A-Z0-9]/g, '');
/** A product family such as EX2300, SRX300 or C9300; "RJ45" and "48" are not. */
const FAMILY = /^[A-Z]{1,5}\d{3,5}[A-Z]{0,3}$/i;

const namesIn = (text: string): string[] =>
  text
    .split(/[\s,;:()"'[\]]+/)
    .map((t) => t.replace(/^[^A-Za-z0-9]+|[^A-Za-z0-9+]+$/g, ''))
    .filter((t) => t.length >= 4 && /[A-Za-z]/.test(t) && /\d/.test(t));

/** Two names are two models when neither is the other with more on the end, and they are of one
 * family (EX2300-24P, EX2300-48P) or each names a family (EX2300, EX4100). */
export function twoModels(a: string, b: string): boolean {
  const [x, y] = [compact(a), compact(b)];
  if (x.startsWith(y) || y.startsWith(x)) return false;
  const [fa, fb] = [a.split('-')[0]!, b.split('-')[0]!];
  if (fa.toUpperCase() === fb.toUpperCase() && a.includes('-') && b.includes('-')) return true;
  return FAMILY.test(fa) && FAMILY.test(fb) && fa.toUpperCase() !== fb.toUpperCase();
}

/** The names to ask about: empty unless the part number, model and description name two. */
export function modelChoices(w: Words): Choice[] {
  const found: Choice[] = [];
  for (const source of ['part', 'model', 'description'] as const) {
    for (const name of namesIn(w[source])) {
      const same = found.find((c) => compact(c.name) === compact(name));
      if (!same) found.push({ name, from: [source] });
      else if (!same.from.includes(source)) same.from.push(source);
    }
  }
  const asked = found.filter((c) => found.some((d) => twoModels(c.name, d.name)));
  return asked.length >= 2 ? asked : [];
}

const SOURCE_WORDS: Record<Source, string> = { part: 'the part number', model: 'the model', description: 'the description' };

export function choiceWords(c: Choice, ordered: boolean): string {
  const from = c.from.map((s) => SOURCE_WORDS[s]);
  if (ordered && c.from.some((s) => s !== 'description')) from.push('the order');
  const last = from.pop()!;
  return `${c.name}, from ${from.length === 0 ? last : `${from.join(', ')} and ${last}`}`;
}

/** An ordered line's box holds something else when the person picks a name its part number (or,
 * with none, its model) does not give. */
function notTheLine(choices: readonly Choice[], picked: Choice): boolean {
  const own = (['part', 'model'] as const).find((s) => choices.some((c) => c.from.includes(s)));
  return own !== undefined && !picked.from.includes(own);
}

export const picked = (w: Words, box: string): Choice | undefined => modelChoices(w).find((c) => c.name === box);

// ---------------------------------------------------------------------------
// What the slip comes to
// ---------------------------------------------------------------------------

export interface LineCount {
  id: string;
  boxes: Boxes;
  /** Recorded against this line: nothing, when the box holds another model. */
  onLine: number;
  /** Still owed after this slip; `null` when nobody has said how many were ordered. */
  owed: number | null;
  /** The other model recorded in its place. */
  instead: string | null;
}

export function countLine(line: ReceiverLine, t: Tally): LineCount {
  const b = boxes(t);
  const choices = modelChoices(line);
  const pick = choices.find((c) => c.name === t.box);
  const count = b.count ?? 0;
  const instead = pick && count > 0 && notTheLine(choices, pick) ? pick.name : null;
  const onLine = instead === null ? count : 0;
  return { id: line.id, boxes: b, onLine, owed: line.owed === null ? null : line.owed - onLine, instead };
}

const lineName = (l: { number: string; part: string; model: string; description: string }) =>
  l.number !== '' ? `line ${l.number}` : l.part || l.model || l.description || 'the item';

export const itemIsEmpty = (i: Item) => !tallied(i) && [i.number, i.part, i.model, i.description].every((x) => x.trim() === '');

export interface Built {
  /** What has to be said or typed before it can be sent. */
  problems: string[];
  units: ({ line: string; serial: string } | { newLine: number; serial: string })[];
  newLines: SlipLine[];
  backorders: { line: string; count: number }[];
}

function toComeOf(t: Tally, name: string, problems: string[]): number | undefined {
  const typed = t.toCome.trim();
  if (typed === '') return undefined;
  if (/^\d{1,6}$/.test(typed) && Number(typed) <= MAX_QUANTITY) return Number(typed);
  problems.push(`"To come" on ${name} should be a whole number.`);
  return undefined;
}

export function buildSlip(d: SlipDraft, lines: readonly ReceiverLine[], starting: boolean): Built {
  const problems: string[] = [];
  const units: Built['units'] = [];
  const newLines: SlipLine[] = [];
  const backorders: Built['backorders'] = [];
  if (starting && d.supplierName.trim() === '') problems.push('Give the supplier’s name as it is on the slip.');
  if (!d.noNumber && !hasPo(d.number)) problems.push('Give the slip number, or tick "Not on the box".');

  const serialFor = (b: Boxes, i: number) => b.serials[i] ?? '';
  const badCount = (name: string) => problems.push(`This slip’s count on ${name} should be a whole number up to 1,000.`);
  const askModel = (name: string) => problems.push(`Say which model is in the box for ${name}.`);

  for (const line of lines) {
    const t = d.lines[line.id] ?? newTally();
    const { boxes: b, instead } = countLine(line, t);
    const name = lineName(line);
    if (b.count === null) {
      badCount(name);
      continue;
    }
    if (b.count > 0 && modelChoices(line).length > 0 && !picked(line, t.box)) askModel(name);
    if (instead !== null) {
      // Not what the line orders: recorded as an item of its own, and the line stays owed.
      const at = newLines.push({ part: '', model: instead, description: line.description, note: '', number: line.number, condition: line.condition }) - 1;
      for (let i = 0; i < b.count; i += 1) units.push({ newLine: at, serial: serialFor(b, i) });
    } else {
      for (let i = 0; i < b.count; i += 1) units.push({ line: line.id, serial: serialFor(b, i) });
    }
    const back = toComeOf(t, name, problems);
    if (back !== undefined) backorders.push({ line: line.id, count: back });
  }

  for (const item of d.items) {
    if (itemIsEmpty(item)) continue;
    const b = boxes(item);
    const name = lineName(item);
    if ([item.part, item.model, item.description].every((x) => x.trim() === '')) {
      problems.push(`Give a part number, a model or a description for ${name}.`);
      continue;
    }
    if (b.count === null) {
      badCount(name);
      continue;
    }
    const back = toComeOf(item, name, problems);
    if (b.count === 0 && back === undefined) {
      problems.push(`Say how many came of ${name}, or remove it.`);
      continue;
    }
    const choices = modelChoices(item);
    const pick = choices.find((c) => c.name === item.box);
    if (b.count > 0 && choices.length > 0 && !pick) askModel(name);
    const at =
      newLines.push({
        part: item.part.trim(),
        model: pick ? pick.name : item.model.trim(),
        description: item.description.trim(),
        note: '',
        number: item.number.trim(),
        condition: item.condition,
        ...(back === undefined ? {} : { backorder: back }),
      }) - 1;
    for (let i = 0; i < b.count; i += 1) units.push({ newLine: at, serial: serialFor(b, i) });
  }

  if (problems.length === 0 && units.length === 0 && backorders.length === 0 && !newLines.some((l) => l.backorder !== undefined)) {
    problems.push('Say what came: give a count on at least one line.');
  }
  if (units.length > MAX_SLIP_UNITS) problems.push('A slip takes up to 1,000 items.');
  if (d.photo !== null && d.priced === null) problems.push('Answer "Does it show prices?" for the photo.');
  return { problems, units, newLines, backorders };
}

const delivery = (d: SlipDraft) => ({ number: d.noNumber ? '' : d.number.trim(), shippedOn: d.shippedOn, receivedOn: d.receivedOn, carrier: d.carrier.trim() });

export interface Also {
  /** Slips the person was shown when asked. */
  shown: string[];
  reason?: string;
}

export function receiveBody(d: SlipDraft, built: Built, ifVersion: number, also: Also): ReceiveBody {
  return { receiveId: d.receiveId, ifVersion, ...delivery(d), units: built.units, newLines: built.newLines, backorders: built.backorders, ...also };
}

/** A slip that starts a purchase: every line is new. */
export function startBody(d: SlipDraft, built: Built, also: Also): StartBody {
  return {
    receiveId: d.receiveId,
    supplierName: d.supplierName.trim(),
    ...delivery(d),
    lines: built.newLines,
    units: built.units.map((u) => ({ line: 'newLine' in u ? u.newLine : 0, serial: u.serial })),
    ...also,
  };
}

const items = (n: number) => (n === 1 ? '1 item' : `${n.toLocaleString('en-GB')} items`);

export const receiveWords = (units: number): string => (units === 0 ? 'Record the slip' : `Receive ${items(units)}`);

/** "What happens": nothing is put into a design from here, so what arrives waits. */
export function whatHappens(d: SlipDraft, lines: readonly ReceiverLine[], purchaseName: string | null): string[] {
  const built = buildSlip(d, lines, purchaseName === null);
  const n = built.units.length;
  const out: string[] = [];
  if (purchaseName === null) {
    out.push('A purchase is started from this slip, with no PO number. Someone with Edit can add it.');
    if (n > 0) out.push(`${items(n)} ${n === 1 ? 'waits' : 'wait'} on it.`);
    return out;
  }
  if (n > 0) out.push(`${items(n)} ${n === 1 ? 'waits' : 'wait'} on ${purchaseName}.`);
  const counted = lines.map((l) => countLine(l, d.lines[l.id] ?? newTally()));
  const owed = counted.reduce((sum, c) => sum + Math.max(0, c.owed ?? 0), 0);
  if (counted.some((c) => c.owed !== null)) out.push(owed === 0 ? 'Nothing stays owed.' : `${owed} ${owed === 1 ? 'stays' : 'stay'} owed.`);
  counted.forEach((c, i) => {
    const line = lines[i]!;
    if (c.instead !== null) out.push(`On ${lineName(line)}, what came is recorded as ${c.instead}, which is not on the order.`);
  });
  const extra = d.items.filter((i) => !itemIsEmpty(i)).length;
  if (extra > 0) out.push(`${extra === 1 ? '1 item is' : `${extra} items are`} not on the order.`);
  return out;
}
