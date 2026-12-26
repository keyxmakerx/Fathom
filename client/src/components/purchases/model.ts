// What the Purchases screens say, worked out without a browser.

import type { Level, PurchaseState, ReceiverSummary, SupplierRef } from '../../api/purchases';

// ---------------------------------------------------------------------------
// Standing: one rule, used by the list's words and by the chips' counts
// ---------------------------------------------------------------------------

export type Standing = 'owed' | 'onway' | 'here' | 'arrived' | 'draft' | 'closed' | 'voided';

export interface Standable {
  state: PurchaseState;
  poNumber: string;
  owed: number | null;
  /** Something has come: a slip that is not voided. */
  came: boolean;
}

/** A PO number of punctuation alone is no number, as the server reads it. */
export const hasPo = (po: string): boolean => /[\p{L}\p{N}]/u.test(po);

export function standing(p: Standable): Standing {
  if (p.state === 'voided') return 'voided';
  if (p.state === 'closed') return 'closed';
  if (p.owed === 0) return 'here';
  if (!p.came) return hasPo(p.poNumber) ? 'onway' : 'draft';
  // Something came. With no ordered quantity on any line nothing says whether more is due.
  return p.owed === null ? 'arrived' : 'owed';
}

export function standingWords(s: Standing, owed: number | null): string {
  switch (s) {
    case 'owed':
      return `${owed ?? 0} owed`;
    case 'onway':
      return 'On its way';
    case 'here':
      return 'All here';
    case 'arrived':
      return 'Arrived';
    case 'draft':
      return 'Draft';
    case 'closed':
      return 'Closed';
    case 'voided':
      return 'Void';
  }
}

export type Chip = 'owed' | 'onway' | 'here' | 'drafts' | 'all';

export const CHIPS: readonly { chip: Chip; words: string }[] = [
  { chip: 'owed', words: 'Still owed' },
  { chip: 'onway', words: 'On its way' },
  { chip: 'here', words: 'All here' },
  { chip: 'drafts', words: 'Drafts' },
  { chip: 'all', words: 'All' },
];

/** A closed purchase with nothing owed is still all here; a void one is only under All. */
export function underChip(chip: Chip, p: Standable): boolean {
  if (chip === 'all') return true;
  const s = standing(p);
  if (chip === 'owed') return s === 'owed';
  if (chip === 'onway') return s === 'onway';
  if (chip === 'drafts') return s === 'draft';
  return s === 'here' || (s === 'closed' && p.owed === 0);
}

export const fromSummary = (s: ReceiverSummary): Standable => ({ state: s.state, poNumber: s.poNumber, owed: s.owed, came: s.lastSlip !== null });

/** A purchase's own page: the same facts from its lines and slips. */
export function fromPurchase(p: {
  state: PurchaseState;
  poNumber: string;
  lines: readonly { quantity: number | null; owed: number | null }[];
  slips: readonly { voidedAt: number | null }[];
}): Standable {
  const ordered = p.lines.filter((l) => l.quantity !== null);
  return {
    state: p.state,
    poNumber: p.poNumber,
    // As the list counts it: more than ordered on one line does not pay off another.
    owed: ordered.length === 0 ? null : ordered.reduce((sum, l) => sum + Math.max(0, l.owed ?? 0), 0),
    came: p.slips.some((s) => s.voidedAt === null),
  };
}

export const purchaseName = (poNumber: string): string => (hasPo(poNumber) ? poNumber : 'No PO yet');

export const supplierWords = (p: { supplier: SupplierRef | null; typedSupplier: string | null }): string => p.supplier?.name ?? p.typedSupplier ?? 'No supplier';

export const CONDITION_WORDS = { '': 'Not said', new: 'New', refurbished: 'Refurbished', used: 'Used' } as const;

// ---------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** "19 Dec 2026" from `YYYY-MM-DD`, with no time zone to shift the day. Anything else as it is. */
export function dayWords(iso: string, now?: Date): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (!m) return iso;
  const words = `${Number(m[3])} ${MONTHS[Number(m[2]) - 1] ?? '?'}`;
  // In a list the year is left off while it is this one.
  return now !== undefined && Number(m[1]) === now.getFullYear() ? words : `${words} ${m[1]}`;
}

/** The local day of a unix time, as `YYYY-MM-DD`. */
export function isoDay(unix: number): string {
  const d = new Date(unix * 1000);
  const two = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

/** The Last slip column: when it was received, else recorded; else when it is due. */
export function lastSlipWords(s: Pick<ReceiverSummary, 'lastSlip' | 'dueOn'>, now: Date = new Date()): string {
  if (s.lastSlip !== null) return dayWords(s.lastSlip.receivedOn !== '' ? s.lastSlip.receivedOn : isoDay(s.lastSlip.at), now);
  return s.dueOn !== '' ? `Due ${dayWords(s.dueOn, now)}` : '';
}

/** A grant's end date, as the unix time its access stops: the start of the day after. */
export function endOfDay(iso: string): number {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (!m) return 0;
  return Math.floor(new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]) + 1).getTime() / 1000);
}

/** The last day of access, for an end that is the start of the next. */
export const endWords = (ends: number): string => dayWords(isoDay(ends - 1));

// ---------------------------------------------------------------------------
// Money: the server's decimal text, never a float
// ---------------------------------------------------------------------------

/** What a person typed as an amount, in the server's form, or `null`. Commas are taken only
 * where they group thousands, so "12,50" is refused rather than read as 1250. */
export function amountTyped(raw: string): string | null {
  const text = raw.trim();
  const plain = /^\d{1,3}(,\d{3})+(\.\d*)?$/.test(text) ? text.replace(/,/g, '') : text;
  const m = /^(\d{1,12})(?:\.(\d{1,4})?)?$/.exec(plain);
  if (!m) return null;
  return m[2] === undefined ? m[1]! : `${m[1]}.${m[2]}`;
}

/** Thousands grouped and at least two decimals; no digit is rounded away. */
export function amountWords(amount: string): string {
  const [whole = '', part = ''] = amount.split('.');
  return `${whole.replace(/\B(?=(\d{3})+(?!\d))/g, ',')}.${part.padEnd(2, '0')}`;
}

export const moneyWords = (amount: string, currency: string): string => `${amountWords(amount)} ${currency}`;

const tenThousandths = (amount: string): bigint | null => {
  const m = /^(\d+)(?:\.(\d{1,4}))?$/.exec(amount);
  return m ? BigInt(m[1]! + (m[2] ?? '').padEnd(4, '0')) : null;
};

const amountOf = (units: bigint): string => {
  const text = units.toString().padStart(5, '0');
  return `${text.slice(0, -4)}.${text.slice(-4)}`.replace(/\.?0+$/, '');
};

/** An amount times a count, in ten-thousandths, or `null` for text that is no amount. */
export function timesQuantity(amount: string, quantity: number): string | null {
  const units = tenThousandths(amount);
  if (units === null || !Number.isSafeInteger(quantity) || quantity < 0) return null;
  return amountOf(units * BigInt(quantity));
}

/** Amounts of one currency added up, exactly, or `null` if one is no amount. */
export function sumAmounts(amounts: readonly string[]): string | null {
  let sum = 0n;
  for (const amount of amounts) {
    const units = tenThousandths(amount);
    if (units === null) return null;
    sum += units;
  }
  return amountOf(sum);
}

/** ADR-0111 decision 3.7: text that looks like a price, in a field receivers read. It is
 * pointed out, not refused. */
export function looksLikeMoney(text: string): boolean {
  return (
    /[£$€¥]\s?\d|\d\s?[£€¥]/.test(text) ||
    /\b(GBP|USD|EUR|AUD|CAD|NZD|CHF)\s?\d|\d\s?(GBP|USD|EUR|AUD|CAD|NZD|CHF)\b/i.test(text) ||
    // 1,150.00 or 980.50, but not part of an address or a version number.
    /(?<![\w.])\d{1,3}(,\d{3})*\.\d{2}(?!\w|[.,]\d)/.test(text)
  );
}

// ---------------------------------------------------------------------------
// Keeping what was typed when someone else saved first
// ---------------------------------------------------------------------------

/** A form's draft moved onto a newer record: what the person changed stays, the rest follows
 * the record. `both` names the fields changed on both sides, where theirs would be replaced. */
export function rebase<T extends object>(draft: T, base: T, fresh: T): { draft: T; both: (keyof T)[] } {
  const next = { ...fresh };
  const both: (keyof T)[] = [];
  for (const key of Object.keys(fresh) as (keyof T)[]) {
    if (draft[key] === base[key]) continue;
    next[key] = draft[key];
    if (fresh[key] !== base[key] && fresh[key] !== draft[key]) both.push(key);
  }
  return { draft: next, both };
}

export const sameFields = <T extends object>(a: T, b: T): boolean => (Object.keys(a) as (keyof T)[]).every((k) => a[k] === b[k]);

// ---------------------------------------------------------------------------
// Access
// ---------------------------------------------------------------------------

const LEVEL_WORDS: Record<Level, string> = { receive: 'Receive', read: 'Read', edit: 'Edit' };

export const levelWords = (level: readonly Level[]): string => (level.length === 0 ? 'No access' : (['receive', 'read', 'edit'] as const).filter((l) => level.includes(l)).map((l) => LEVEL_WORDS[l]).join(' and '));

export const sizeWords = (bytes: number): string =>
  bytes >= 1024 * 1024 ? `${(bytes / (1024 * 1024)).toFixed(1)} MB` : bytes >= 1024 ? `${Math.round(bytes / 1024)} KB` : `${bytes} bytes`;
