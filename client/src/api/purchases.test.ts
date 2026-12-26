import { describe, expect, it } from 'vitest';

import { ApiRefusal } from './errors';
import { asConflict, hasMoved, parseList, parsePurchase, PurchaseConflict } from './purchases';

const bytes = (v: unknown) => new TextEncoder().encode(JSON.stringify(v));

const line = { id: 'L1', part: 'EX-1', model: '', description: 'A switch', useAt: 'Branch A', note: '', number: '10', condition: 'new', quantity: 6, received: 4, owed: 2, backorder: null, backorderDiffers: false };
const price = { amount: '980', currency: 'GBP', by: 'U', at: 1 };
const file = { id: 'F1', name: 'Slip photo 1.jpg', media: 'image', notChecked: false, size: 10, addedBy: 'U', addedAt: 1, deletedBy: null, deletedAt: null };
const purchase = {
  id: 'P1', version: 3, state: 'open', supplier: { id: 'S1', name: 'Example Supply' }, typedSupplier: null,
  poNumber: 'PO-1', deliverTo: '', contact: '', orderedOn: '', dueOn: '', supplierOrder: '', reference: '',
  lines: [line], slips: [], files: [file], createdBy: 'U', createdAt: 1, updatedBy: 'U', updatedAt: 1,
};
const priced = { ...purchase, lines: [{ ...line, price }], files: [{ ...file, kind: 'slip', revision: 1 }], priceVersion: 1, pricedBy: 'U', pricedAt: 1 };

describe('parsePurchase', () => {
  it('builds a receiver’s purchase with no price field, whatever the answer held', () => {
    // A server that sent a price to a receiver would still have it dropped here.
    const got = parsePurchase(bytes({ level: ['receive'], purchase: priced })).body;
    expect(got.kind).toBe('receiver');
    expect(JSON.stringify(got)).not.toMatch(/price|amount|currency|980|GBP|"kind":"slip"|revision/);
  });

  it('reads prices and file kinds for Read and Edit', () => {
    for (const level of [['read'], ['edit'], ['receive', 'read']]) {
      const got = parsePurchase(bytes({ level, purchase: priced })).body;
      expect(got.kind).toBe('full');
      if (got.kind !== 'full') continue;
      expect(got.lines[0]!.price).toEqual(price);
      expect(got.files[0]!.kind).toBe('slip');
    }
  });

  it('throws on a full answer without a price, and on a level it does not know', () => {
    expect(() => parsePurchase(bytes({ level: ['read'], purchase }))).toThrow(/price/);
    expect(() => parsePurchase(bytes({ level: ['steward'], purchase }))).toThrow(/level/);
    expect(() => parsePurchase(bytes({ level: ['receive'], purchase: { ...purchase, state: 'gone' } }))).toThrow(/state/);
  });
});

describe('parseList', () => {
  const row = { id: 'P1', version: 1, state: 'open', supplier: null, typedSupplier: 'Sample Networks', poNumber: '', dueOn: '', lines: 1, useAt: [], owed: null, lastSlip: { at: 5, receivedOn: '' }, createdAt: 1, updatedAt: 1 };

  it('gives a receiver rows with no total', () => {
    const got = parseList(bytes({ level: ['receive'], purchases: [{ ...row, total: { amount: '5', currency: 'GBP' } }] }));
    expect(got.kind).toBe('receiver');
    expect(JSON.stringify(got.rows)).not.toMatch(/total|GBP/);
  });

  it('needs the total for Read and Edit', () => {
    expect(() => parseList(bytes({ level: ['edit'], purchases: [row] }))).toThrow(/total/);
    const got = parseList(bytes({ level: ['edit'], purchases: [{ ...row, total: null }] }));
    expect(got.kind === 'full' && got.rows[0]!.total).toBe(null);
  });
});

describe('a 409 that names what is in the way', () => {
  const refusal = (v: unknown) => new ApiRefusal(409, JSON.stringify(v), null);
  const of = (v: unknown) => (asConflict(refusal(v)) as PurchaseConflict).conflict;
  const slip = { slip: 'S', purchase: 'P', supplier: 'Example Supply', number: '77310', units: 4, by: 'U', byName: 'Sam', at: 9 };

  it('becomes typed data', () => {
    expect(of({ clash: 'po', id: 'P2' })).toEqual({ kind: 'po', id: 'P2' });
    expect(of({ clash: 'supplier', id: 'S2' })).toEqual({ kind: 'supplier', id: 'S2' });
    expect(of({ clash: 'slip', recorded: slip })).toMatchObject({ kind: 'slip', recorded: { byName: 'Sam', purchase: 'P' } });
    expect(of({ question: [slip] })).toMatchObject({ kind: 'question', slips: [{ number: '77310' }] });
    expect(of({ refused: [{ unit: 'U1', why: 'no' }, { entry: 'E1', why: 'gone' }] })).toEqual({ kind: 'refused', units: [{ id: 'U1', why: 'no' }, { id: 'E1', why: 'gone' }] });
  });

  it('leaves a sentence as it came, and knows a moved version', () => {
    const moved = new ApiRefusal(409, 'changed since you opened it; it is now version 4', null);
    expect(asConflict(moved)).toBe(moved);
    expect(hasMoved(moved)).toBe(true);
    expect(hasMoved(new ApiRefusal(409, 'this purchase is closed', null))).toBe(false);
  });
});
