// "Start an order" (ADR-0111): the quantities short, and the new purchase they pre-fill.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { type Answered, type LineInput, type Purchase } from '../../api/purchases';
import { addStock, setStockLevel, shipStock, shortToOrder } from '../../document/stock';
import { closet } from '../verify/fixture';
import { newMemory } from './memory';
import { addOrderLines, orderDraft, PurchaseEditor } from './PurchaseEditor';
import { PurchasesPage } from './PurchasesPage';
import { askToStartOrder, orderStarted, orderToStart } from './placeRequest';

const sent: { version: number; line: LineInput }[] = [];
vi.mock('../../api/purchases', async (load) => ({
  ...(await load<typeof import('../../api/purchases')>()),
  addLine: vi.fn(async (_org: string, id: string, version: number, line: LineInput) => {
    if (line.model === 'REFUSED') throw new Error('no');
    sent.push({ version, line });
    return { levels: ['edit'], body: { id, version: version + 1 } };
  }),
}));

beforeEach(() => {
  sent.length = 0;
  orderStarted();
});

const by = { actor: 'a' };

describe('the quantity short of each level', () => {
  it('counts spares, what is on order and what is in transit, and leaves off what they cover', () => {
    let doc = closet().doc;
    for (const [model, atLeast] of [['SFP-10G-SR', 8], ['SFP-10G-LR', 2], ['PWR-715WAC', 1]] as const) doc = setStockLevel(doc, model, atLeast, by);
    doc = addStock(doc, { part: 'optic', model: 'SFP-10G-SR', count: 2 }, by).doc;
    doc = addStock(doc, { part: 'optic', model: 'SFP-10G-SR', state: 'on_order', count: 1 }, by).doc;
    const coming = addStock(doc, { part: 'optic', model: 'SFP-10G-SR', state: 'on_order', count: 3 }, by);
    doc = shipStock(coming.doc, coming.ids[0]!, { carrier: 'DHL' }, by);
    doc = addStock(doc, { part: 'optic', model: 'SFP-10G-LR', state: 'on_order', count: 2 }, by).doc;
    expect(shortToOrder(doc)).toEqual([
      { model: 'PWR-715WAC', quantity: 1 },
      { model: 'SFP-10G-SR', quantity: 2 },
    ]);
  });
});

const lines = [{ model: 'SFP-10G-SR', quantity: 2 }, { model: 'PWR-715WAC', quantity: 1 }];

describe('the new purchase they start', () => {
  it('opens on Purchases with a line for each, for the organisation asked for', () => {
    askToStartOrder({ organisation: 'org', lines });
    expect(orderToStart('another')).toBeNull();
    const memory = newMemory();
    const html = renderToStaticMarkup(createElement(PurchasesPage, { organisation: 'org', organisationName: 'Example Org', memory }));
    expect(html).toContain('New purchase');
    expect(html).toContain('data-testid="order-lines"');
    expect(html).toMatch(/aria-label="Quantity of SFP-10G-SR"[^>]*value="2"/);
    expect(html).toMatch(/aria-label="Quantity of PWR-715WAC"[^>]*value="1"/);
  });

  it('an ordinary new purchase has no lines', () => {
    const memory = newMemory();
    const form = () => renderToStaticMarkup(createElement(PurchaseEditor, { organisation: 'org', purchase: null, memory, onSaved: () => {}, onCancel: () => {}, onOpen: () => {} }));
    expect(form()).not.toContain('order-lines');
    memory.drafts.set('new', orderDraft(lines));
    expect(form()).toContain('order-lines');
    expect(sent).toEqual([]);
  });

  it('adds each line at the version the last left, and says which were refused', async () => {
    const made = { levels: ['edit'], body: { id: 'P1', version: 1 } } as unknown as Answered<Purchase>;
    const { saved, missed } = await addOrderLines('org', made, [{ model: 'A', quantity: '2' }, { model: 'REFUSED', quantity: '1' }, { model: 'B', quantity: ' 3 ' }]);
    expect(sent.map((s) => [s.version, s.line.model, s.line.quantity, s.line.useAt])).toEqual([[1, 'A', 2, ''], [2, 'B', 3, '']]);
    expect(saved.body.version).toBe(3);
    expect(missed).toHaveLength(1);
    expect(missed[0]).toContain('REFUSED × 1');
  });
});
