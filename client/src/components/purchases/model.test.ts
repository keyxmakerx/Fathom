import { describe, expect, it } from 'vitest';

import {
  amountTyped,
  amountWords,
  dayWords,
  endOfDay,
  endWords,
  fromPurchase,
  hasPo,
  lastSlipWords,
  levelWords,
  looksLikeMoney,
  purchaseName,
  rebase,
  standing,
  standingWords,
  sumAmounts,
  timesQuantity,
  underChip,
  type Standable,
} from './model';

const p = (over: Partial<Standable> = {}): Standable => ({ state: 'open', poNumber: 'PO-1', owed: 4, came: true, ...over });

describe('standing', () => {
  it('says N owed once something has come and something is still owed', () => {
    expect(standing(p())).toBe('owed');
    expect(standingWords('owed', 4)).toBe('4 owed');
  });

  it('is on its way with a PO number and nothing come, and a draft without one', () => {
    expect(standing(p({ came: false }))).toBe('onway');
    expect(standing(p({ came: false, poNumber: '' }))).toBe('draft');
    // Punctuation alone is no PO number.
    expect(standing(p({ came: false, poNumber: '--' }))).toBe('draft');
    expect(standing(p({ came: false, owed: null }))).toBe('onway');
  });

  it('is all here when nothing is owed', () => {
    expect(standing(p({ owed: 0 }))).toBe('here');
  });

  it('does not call a slip with no ordered quantities owed or all here', () => {
    expect(standing(p({ owed: null }))).toBe('arrived');
  });

  it('says closed and void before anything else', () => {
    expect(standing(p({ state: 'closed' }))).toBe('closed');
    expect(standing(p({ state: 'voided', owed: 0 }))).toBe('voided');
  });

  it('counts the chips by the same rule', () => {
    const all = [p(), p({ came: false }), p({ owed: 0 }), p({ came: false, poNumber: '' }), p({ state: 'closed', owed: 0 }), p({ state: 'closed' }), p({ state: 'voided', owed: 0 })];
    const count = (chip: Parameters<typeof underChip>[0]) => all.filter((x) => underChip(chip, x)).length;
    expect([count('owed'), count('onway'), count('here'), count('drafts'), count('all')]).toEqual([1, 1, 2, 1, 7]);
  });

  it('works out owed from a purchase’s lines as the list does', () => {
    const got = fromPurchase({
      state: 'open',
      poNumber: 'PO-1',
      lines: [
        { quantity: 2, owed: -1 },
        { quantity: 3, owed: 2 },
        { quantity: null, owed: null },
      ],
      slips: [{ voidedAt: 5 }],
    });
    expect(got).toEqual({ state: 'open', poNumber: 'PO-1', owed: 2, came: false });
  });
});

describe('names and dates', () => {
  it('calls a purchase with no PO number No PO yet', () => {
    expect(purchaseName('')).toBe('No PO yet');
    expect(purchaseName('PO-2041')).toBe('PO-2041');
    expect(hasPo(' . ')).toBe(false);
  });

  it('writes a day without moving it', () => {
    expect(dayWords('2026-12-03')).toBe('3 Dec 2026');
    expect(dayWords('2026-12-03', new Date(2026, 5, 1))).toBe('3 Dec');
    expect(dayWords('2027-01-03', new Date(2026, 5, 1))).toBe('3 Jan 2027');
    expect(dayWords('')).toBe('');
  });

  it('shows the received date, else the day recorded, else when it is due', () => {
    const now = new Date(2026, 11, 26);
    const at = Math.floor(new Date(2026, 11, 17, 12).getTime() / 1000);
    expect(lastSlipWords({ lastSlip: { at, receivedOn: '2026-12-19' }, dueOn: '2026-12-29' }, now)).toBe('19 Dec');
    expect(lastSlipWords({ lastSlip: { at, receivedOn: '' }, dueOn: '' }, now)).toBe('17 Dec');
    expect(lastSlipWords({ lastSlip: null, dueOn: '2026-12-29' }, now)).toBe('Due 29 Dec');
    expect(lastSlipWords({ lastSlip: null, dueOn: '' }, now)).toBe('');
  });

  it('keeps a grant through the whole of its last day', () => {
    const ends = endOfDay('2026-12-31');
    expect(endWords(ends)).toBe('31 Dec 2026');
    expect(ends).toBeGreaterThan(Math.floor(new Date(2026, 11, 31, 23, 59).getTime() / 1000));
    expect(endOfDay('')).toBe(0);
  });
});

describe('money', () => {
  it('takes an amount as typed and refuses one it would have to guess at', () => {
    expect(amountTyped('980')).toBe('980');
    expect(amountTyped(' 1,150.00 ')).toBe('1150.00');
    expect(amountTyped('49.')).toBe('49');
    expect(amountTyped('12,50')).toBe(null);
    expect(amountTyped('-3')).toBe(null);
    expect(amountTyped('1.23456')).toBe(null);
    expect(amountTyped('1234567890123')).toBe(null);
  });

  it('groups thousands and rounds nothing away', () => {
    expect(amountWords('8420')).toBe('8,420.00');
    expect(amountWords('0.1234')).toBe('0.1234');
    expect(amountWords('999999999999.9999')).toBe('999,999,999,999.9999');
  });

  it('multiplies without a float', () => {
    expect(timesQuantity('980.00', 6)).toBe('5880');
    expect(timesQuantity('0.1', 3)).toBe('0.3');
    // A float gets this one wrong.
    expect(timesQuantity('999999999999.9999', 100000)).toBe('99999999999999990');
    expect(timesQuantity('0', 3)).toBe('0');
    expect(timesQuantity('x', 3)).toBe(null);
  });

  it('adds amounts without a float', () => {
    expect(sumAmounts(['0.1', '0.2'])).toBe('0.3');
    expect(sumAmounts(['999999999999999.9999', '0.0001'])).toBe('1000000000000000');
    expect(sumAmounts([])).toBe('0');
    expect(sumAmounts(['1', 'x'])).toBe(null);
  });

  it('points out text that looks like a price', () => {
    for (const text of ['£980 each', 'agreed 980.00.', 'USD 40', '40 EUR', 'total 1,150.00']) expect(looksLikeMoney(text), text).toBe(true);
    for (const text of ['EX4100-48P', 'SFP-10G-SR', '48 port switch', '10.0.20.5', '192.168.10.25', 'version 21.4R3', 'PO-2041', 'rack 3, unit 12']) expect(looksLikeMoney(text), text).toBe(false);
  });
});

describe('rebase', () => {
  const base = { a: '1', b: '2', c: '3' };

  it('keeps what was typed and takes the rest from the newer record', () => {
    const got = rebase({ a: 'mine', b: '2', c: '3' }, base, { a: '1', b: 'theirs', c: '3' });
    expect(got).toEqual({ draft: { a: 'mine', b: 'theirs', c: '3' }, both: [] });
  });

  it('names a field both changed', () => {
    expect(rebase({ a: 'mine', b: '2', c: '3' }, base, { a: 'theirs', b: '2', c: '3' }).both).toEqual(['a']);
    expect(rebase({ a: 'same', b: '2', c: '3' }, base, { a: 'same', b: '2', c: '3' }).both).toEqual([]);
  });
});

describe('levelWords', () => {
  it('names a level in one order', () => {
    expect(levelWords(['edit', 'receive'])).toBe('Receive and Edit');
    expect(levelWords([])).toBe('No access');
  });
});
