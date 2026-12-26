import { createElement, type ReactElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { PurchaseList as List, ReceiverPurchase } from '../../api/purchases';
import { newMemory, type KeptSlip, type PurchasesMemory } from './memory';
import { PurchaseList } from './PurchaseList';
import { SlipForm } from './ReceivePage';
import { newSlipDraft, newTally } from './receiving';
import { SlipPhoto } from './SlipPhoto';
import { mayChangeSlip, Slips } from './Slips';

const noop = () => undefined;
const html = (el: ReactElement) => renderToStaticMarkup(el);

const line = {
  id: 'L1', number: '20', part: 'EX2300-24P', model: '', description: 'Switch EX2300-48P', useAt: 'Branch A', note: '', condition: 'new' as const,
  quantity: 5, received: 0, owed: 5, backorder: null, backorderDiffers: false,
};
const slip = { id: 'K1', number: '77310', shippedOn: '', receivedOn: '2026-12-19', carrier: '', units: 4, createdBy: 'ROB', createdAt: 0, voidedAt: null };
const purchase: ReceiverPurchase = {
  kind: 'receiver', id: 'P1', version: 2, state: 'open', supplier: { id: 'S1', name: 'Example Supply' }, typedSupplier: null,
  poNumber: 'PO-2041', deliverTo: '', contact: '', orderedOn: '', dueOn: '', supplierOrder: '', reference: '',
  slips: [slip], lines: [line], files: [], createdAt: 0, updatedAt: 0,
};

const form = (memory: PurchasesMemory, edit = false) =>
  html(
    createElement(SlipForm, {
      organisation: 'O', purchase: 'P1', memory, onBack: noop, onRecorded: noop, onOpen: noop,
      lines: purchase.lines, supplier: 'Example Supply', name: 'PO-2041', version: 2, edit, supplierNames: [], onReload: noop,
    }),
  );

const typed = (patch: Partial<KeptSlip> = {}): PurchasesMemory => {
  const memory = newMemory();
  const draft = { ...newSlipDraft('R', '2026-12-19', false), number: '77310', lines: { L1: { ...newTally(), count: '3', serials: 'DEMO-SW-0201 DEMO-SW-0202', open: true } } };
  memory.drafts.set('receive:P1', { name: 'PO-2041', draft, shown: [], lost: [], pending: null, outcome: null, photo: '', ...patch } satisfies KeptSlip);
  return memory;
};

describe('the receiving page', () => {
  it('has no price, total or currency anywhere', () => {
    const out = form(typed());
    expect(out).not.toMatch(/Price each|Total|Each<|GBP|980|currency/i);
    expect(out).toContain('Receive 3 items');
    expect(out).toContain('3 items wait on PO-2041.');
  });

  it('shows what was typed again, warns about the serials and asks which model', () => {
    const out = form(typed());
    expect(out).toContain('value="77310"');
    expect(out).toContain('2 of 3');
    expect(out).toContain('1 more to add, or say it is not on the box.');
    expect(out).toContain('Which one is in the box?');
    expect(out).not.toMatch(/type="radio"[^>]*checked/);
    expect(out).not.toMatch(/receive__send"[^>]*disabled/);
  });

  it('after a lost answer offers to try again, and after an earlier record sends no more', () => {
    expect(form(typed({ outcome: { kind: 'unknown' } }))).toContain('Try again');
    const spent = form(typed({ outcome: { kind: 'recorded', earlier: true, purchase: 'P1', slip: 'K1' } }));
    expect(spent).toContain('Open the recorded slip');
    expect(spent).not.toContain('receive__send');
  });

  it('offers Record anyway to Edit alone', () => {
    const outcome = { kind: 'clash' as const, recorded: { slip: 'K1', purchase: 'P2', supplier: 'Example Supply', number: '77310', units: 17, byName: 'Ann Alder', at: 0 } };
    const receiver = form(typed({ outcome }));
    expect(receiver).toContain('Slip 77310 from Example Supply is already recorded, by Ann Alder');
    expect(receiver).toContain('Open it');
    expect(receiver).not.toContain('Record anyway');
    expect(form(typed({ outcome }), true)).toContain('Record anyway');
  });
});

describe('the slip photo', () => {
  const photo = { name: 'slip.jpg', size: 2048, type: 'image/jpeg' } as File;

  it('asks whether it shows prices with nothing chosen', () => {
    const out = html(createElement(SlipPhoto, { draft: { photo, priced: null }, edit: false, onChange: noop, group: 'g' }));
    expect(out).toContain('Does it show prices?');
    expect(out).not.toContain('checked=""');
    expect(out).toContain('accept="image/*"');
  });
});

describe('slips on a purchase', () => {
  const acts = { organisation: 'O', organisationName: 'Example Org', me: 'ROB', memory: newMemory(), onAnswered: noop, onOpen: noop };

  it('offers Print the slip to whoever sees the purchase', () => {
    for (const levels of [['receive'], ['read'], ['edit']] as const) {
      expect(html(createElement(Slips, { purchase, levels, acts }))).toContain('Print the slip');
    }
  });

  it('lets a receiver correct and void their own slip only', () => {
    const own = html(createElement(Slips, { purchase, levels: ['receive'], acts }));
    expect(own).toMatch(/Number and dates[\s\S]*Void/);
    const other = html(createElement(Slips, { purchase, levels: ['receive'], acts: { ...acts, me: 'TIA' } }));
    expect(other).not.toMatch(/>Number and dates<|>Void</);
    expect(mayChangeSlip(purchase, slip, ['edit'], 'TIA')).toBe(true);
    expect(mayChangeSlip(purchase, slip, ['read'], 'ROB')).toBe(false);
    expect(mayChangeSlip({ state: 'voided' }, slip, ['edit'], 'ROB')).toBe(false);
  });
});

describe('starting from a slip', () => {
  const list = (levels: ('receive' | 'read' | 'edit')[]) =>
    html(createElement(PurchaseList, { list: { kind: 'receiver', levels, rows: [] } as List, chip: 'all', mayGrant: false, onChip: noop, onOpen: noop, onNew: noop, onStart: noop, onAccess: noop }));

  it('is offered to Receive and to Edit, not to Read alone', () => {
    expect(list(['receive'])).toContain('Start from a slip');
    expect(list(['edit'])).toContain('Start from a slip');
    expect(list(['read'])).not.toContain('Start from a slip');
  });
});
