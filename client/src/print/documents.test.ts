import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { FullPurchase, PricedLine, Purchase, Slip, SlipContents, SlipUnit } from '../api/purchases';
import { emptyDocument } from '../document/model';
import { addStock, stockItem, writeOff } from '../document/stock';
import { DocumentPage } from './DocumentPage';
import { SERIALS_PER_ROW, orderDocument, paginateDocument, slipDocument, slipSource, writeOffDocument, writtenOffBy, type DocumentSheet, type SlipSource } from './documents';

const price = (amount: string, currency = 'GBP') => ({ amount, currency, by: 'U', at: 0 });
const line = (n: number, patch: Partial<PricedLine> = {}): PricedLine => ({
  id: `L${n}`, number: `${n}0`, part: `PART-${n}`, model: '', description: '', useAt: '', note: '', condition: 'new',
  quantity: 1, received: 0, owed: 1, backorder: null, backorderDiffers: false, price: price('1'), ...patch,
});
const order = (patch: Partial<FullPurchase> = {}): FullPurchase => ({
  kind: 'full', id: 'P', version: 1, state: 'open', supplier: { id: 'S', name: 'Example Supply' }, typedSupplier: null,
  poNumber: 'PO-2041', deliverTo: 'Head office store', contact: '', orderedOn: '2026-12-03', dueOn: '', supplierOrder: 'SO-55120', reference: '',
  slips: [], lines: [line(1)], files: [], priceVersion: 1, createdAt: 0, updatedAt: 0, ...patch,
});
const totals = (s: DocumentSheet) => s.rows.filter((r) => r.total).map((r) => r.cells[r.cells.length - 1]);
const facts = (s: DocumentSheet) => Object.fromEntries(s.facts.map((f) => [f.label, f.value]));

describe('the purchase order', () => {
  it('holds the facts, the lines and an exact total', () => {
    const s = orderDocument(
      order({
        lines: [
          line(1, { quantity: 6, price: price('980'), useAt: 'Branch A' }),
          line(2, { quantity: 5, price: price('410'), condition: 'refurbished', useAt: 'Branch B' }),
          line(3, { quantity: 10, price: price('49'), useAt: 'Branch A' }),
        ],
      }),
      'Example Org',
    );
    expect(s.title).toBe('Purchase order PO-2041');
    expect(s.organisation).toBe('Example Org');
    expect(s.marks).toEqual([]);
    expect(facts(s)).toEqual({ Supplier: 'Example Supply', 'Deliver to': 'Head office store', 'For use at': 'Branch A, Branch B', Date: '3 Dec 2026', 'Supplier order': 'SO-55120' });
    expect(s.rows[0]!.cells).toEqual(['10', { lines: ['PART-1'] }, '', 'New', '6', '980.00 GBP', '5,880.00 GBP']);
    expect(totals(s)).toEqual(['8,420.00 GBP']);
    expect(s.notes).toEqual([]);
  });

  it('adds in decimal, where floating point would not', () => {
    const exact = orderDocument(order({ lines: [line(1, { price: price('0.1') }), line(2, { price: price('0.2') })] }), 'O');
    expect(totals(exact)).toEqual(['0.30 GBP']);
    const large = orderDocument(order({ lines: [line(1, { quantity: 1000, price: price('999999999999.9999') }), line(2, { price: price('0.0001') })] }), 'O');
    expect(totals(large)).toEqual(['999,999,999,999,999.9001 GBP']);
  });

  it('gives a total for each currency and never adds two together', () => {
    const s = orderDocument(order({ lines: [line(1, { price: price('5') }), line(2, { price: price('7', 'EUR') }), line(3, { price: price('2') })] }), 'O');
    expect(totals(s)).toEqual(['7.00 GBP', '7.00 EUR']);
  });

  it('says Not known for a line with no price or quantity, and which lines the total leaves out', () => {
    const s = orderDocument(order({ lines: [line(1, { price: price('5') }), line(2, { price: null }), line(3, { number: '', quantity: null })] }), 'O');
    expect(s.rows[1]!.cells.slice(4)).toEqual(['1', 'Not known', 'Not known']);
    expect(s.rows[2]!.cells.slice(4)).toEqual(['Not known', '1.00 GBP', 'Not known']);
    expect(totals(s)).toEqual(['5.00 GBP']);
    expect(s.notes).toEqual(['The total leaves out line 20 and the line for PART-3, which are not known.']);
    const none = orderDocument(order({ lines: [line(1, { price: null })] }), 'O');
    expect(totals(none)).toEqual(['Not known']);
  });

  it('marks an order with no PO number Draft and a voided one Void', () => {
    const draft = orderDocument(order({ poNumber: ' - ' }), 'O');
    expect([draft.title, draft.marks]).toEqual(['Purchase order', ['Draft']]);
    expect(orderDocument(order({ state: 'voided' }), 'O').marks).toEqual(['Void']);
    expect(orderDocument(order({ state: 'voided', poNumber: '' }), 'O').marks).toEqual(['Draft', 'Void']);
    expect(orderDocument(order({ state: 'closed' }), 'O').marks).toEqual([]);
  });
});

const slip: Slip = { id: 'K', number: '77310', shippedOn: '2026-12-18', receivedOn: '2026-12-19', carrier: 'Example Freight', units: 0, createdBy: 'U', createdAt: 0, voidedAt: null };
const unit = (lineId: string, serial: string, n: number): SlipUnit => ({ id: `${lineId}-${n}`, line: lineId, serial, state: 'waiting', claimed: false, design: null, node: null, checked: false, placedMine: false });
const units = (lineId: string, count: number): SlipUnit[] => Array.from({ length: count }, (_, i) => unit(lineId, `DEMO-${lineId}-${String(i + 1).padStart(4, '0')}`, i));
const serialsOf = (s: DocumentSheet) => s.rows.flatMap((r) => r.cells.flatMap((c) => (typeof c === 'object' && 'serials' in c ? c.serials : [])));

describe('the packing slip', () => {
  const full = order({ lines: [line(1, { quantity: 6, owed: 2, price: price('9871.23') }), line(2, { price: price('4567.89') })] });
  const held: SlipContents = { units: [...units('L1', 3), unit('L1', '', 9)], backorders: [{ line: 'L1', count: 1 }] };

  it('holds no price, currency or total, even for a purchase that has them', () => {
    const s = slipDocument(slipSource(full as Purchase), slip, held, 'Example Org', 'sam@example.invalid');
    expect(JSON.stringify([s, slipSource(full)])).not.toMatch(/9871|9,871|4567|4,567|GBP|price|total|amount|currency/i);
    expect(facts(s)).toEqual({
      'Slip number': '77310', Supplier: 'Example Supply', 'PO number': 'PO-2041', Shipped: '18 Dec 2026', Received: '19 Dec 2026', Carrier: 'Example Freight', 'Received by': 'sam@example.invalid',
    });
    expect(s.rows).toHaveLength(1);
    expect(s.rows[0]!.cells).toEqual(['10', { lines: ['PART-1'] }, 'New', '4', { serials: ['DEMO-L1-0001', 'DEMO-L1-0002', 'DEMO-L1-0003', '1 with no serial'] }, { lines: ['2', 'Slip said 1'] }]);
  });

  it('cannot be handed a priced line', () => {
    // @ts-expect-error a line with a price is not a slip's line
    const source: SlipSource = full;
    expect(source).toBe(full);
  });

  it('goes on to more rows for many serials, losing none', () => {
    const many = slipDocument(slipSource(full), slip, { units: units('L1', 2 * SERIALS_PER_ROW + 3), backorders: [] }, 'O', null);
    expect(many.rows.map((r) => (r.cells[4] as { serials: string[] }).serials.length)).toEqual([SERIALS_PER_ROW, SERIALS_PER_ROW, 3]);
    expect(serialsOf(many)).toHaveLength(2 * SERIALS_PER_ROW + 3);
    expect(many.rows[1]!.cells.slice(0, 4)).toEqual(['10', { lines: ['PART-1', 'continued'] }, '', '']);
    expect(facts(many)['Received by']).toBeUndefined();
  });

  it('says Void, and Not on the box, and lists a line that is all back order', () => {
    const s = slipDocument(slipSource(full), { ...slip, number: '', voidedAt: 5 }, { units: [], backorders: [{ line: 'L2', count: 1 }] }, 'O', null);
    expect([s.title, s.marks, facts(s)['Slip number']]).toEqual(['Packing slip', ['Void'], 'Not on the box']);
    expect(s.rows.map((r) => [r.cells[0], r.cells[3], r.cells[4]])).toEqual([['20', '0', '']]);
    expect(slipDocument(slipSource(order({ state: 'voided' })), slip, held, 'O', null).marks).toEqual(['Void']);
  });
});

describe('the write-off record', () => {
  it('says what, why, whether wiped, who and when, from the design', () => {
    const added = addStock(emptyDocument(), { part: 'device', model: 'EX4100-48P', serial: 'DEMO-SW-9' }, { actor: 'ADDER', now: Date.UTC(2026, 0, 2, 12) });
    const doc = writeOff(added.doc, added.ids[0]!, { reason: 'broken', wiped: 'yes', note: 'Dropped <b>hard</b>' }, { actor: 'SAM', now: Date.UTC(2026, 11, 20, 12) });
    const item = stockItem(doc, added.ids[0]!)!;
    expect(writtenOffBy(doc, item.id)).toEqual({ account: 'SAM', at: Date.UTC(2026, 11, 20, 12) });
    const s = writeOffDocument(item, 'sam@example.invalid', '2026-12-20');
    expect(s.organisation).toBeNull();
    expect(facts(s)).toEqual({
      Item: 'EX4100-48P', Kind: expect.any(String), Serial: 'DEMO-SW-9', Reason: 'Broken', 'Data wiped': 'Yes', 'Written off': '20 Dec 2026', By: 'sam@example.invalid', Note: 'Dropped <b>hard</b>',
    });
    expect(facts(writeOffDocument(item, null, null)).By).toBe('Name not known on this computer');
    const html = renderToStaticMarkup(createElement(DocumentPage, { sheet: s, content: { rows: [], tail: false }, paper: 'A4', printedAt: new Date(2026, 11, 26), page: 1, of: 1 }));
    expect(html).toContain('Dropped &lt;b&gt;hard&lt;/b&gt;');
    expect(html).toContain('Printed from Fathom, 26 Dec 2026');
    expect(html).not.toContain('<table');
  });
});

describe('page breaks', () => {
  const heights = { head: 300, cont: 50, thead: 40, tail: 0 };
  const rows = (n: number, h = 100) => Array.from({ length: n }, () => h);

  it('counts the head on the first page and the table head on every page', () => {
    // 1000 high: 300 + 40 + 6 rows; then 50 + 40 + 9 rows.
    expect(paginateDocument({ ...heights, rows: rows(20) }, 1000).map((p) => p.rows.length)).toEqual([6, 9, 5]);
    expect(paginateDocument({ ...heights, rows: rows(20) }, 1000).flatMap((p) => p.rows)).toEqual(Array.from({ length: 20 }, (_, i) => i));
    // Without the table head's 40 a seventh row would fit here.
    expect(paginateDocument({ ...heights, rows: rows(7) }, 1030).map((p) => p.rows.length)).toEqual([6, 1]);
  });

  it('moves the notes to a page of their own when they do not fit', () => {
    expect(paginateDocument({ ...heights, rows: rows(6), tail: 80 }, 1000)).toEqual([
      { rows: [0, 1, 2, 3, 4, 5], tail: false },
      { rows: [], tail: true },
    ]);
    expect(paginateDocument({ ...heights, rows: rows(2), tail: 80 }, 1000)).toEqual([{ rows: [0, 1], tail: true }]);
  });

  it('keeps a row too tall for any page, and starts the table on page two when the head fills page one', () => {
    expect(paginateDocument({ ...heights, rows: [2000, 100] }, 1000).map((p) => p.rows)).toEqual([[], [0], [1]]);
    expect(paginateDocument({ ...heights, head: 980, rows: rows(1) }, 1000).map((p) => p.rows)).toEqual([[], [0]]);
    expect(paginateDocument({ ...heights, rows: [] }, 1000)).toEqual([{ rows: [], tail: false }]);
  });

  it('draws the table head and the marks again on a later page', () => {
    const s = orderDocument(order({ state: 'voided', lines: [line(1), line(2)] }), 'Example Org');
    const html = renderToStaticMarkup(createElement(DocumentPage, { sheet: s, content: { rows: [1], tail: false }, paper: 'Letter', printedAt: new Date(2026, 11, 26), page: 2, of: 2 }));
    expect(html).toContain('<thead>');
    expect(html).toContain('Void');
    expect(html).toContain('PART-2');
    expect(html).not.toContain('PART-1');
    expect(html).not.toContain('Deliver to');
    expect(html).toContain('Page 2 of 2');
  });
});
