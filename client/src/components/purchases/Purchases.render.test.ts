import { createElement, type ReactElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { Grant } from '../../api/purchaseGrants';
import type { FullPurchase, PurchaseList as List, ReceiverPurchase } from '../../api/purchases';
import type { Teams } from '../../api/teams';
import { AccessView } from './AccessPage';
import { Files, fitName } from './Files';
import { LineEditor, lineDraft } from './LineEditor';
import { newMemory } from './memory';
import { PurchaseDetail, RECEIVER_SENTENCE } from './PurchaseDetail';
import { draftOf, PurchaseEditor } from './PurchaseEditor';
import { PurchaseList } from './PurchaseList';

const noop = () => undefined;
const html = (el: ReactElement) => renderToStaticMarkup(el);
const now = new Date(2026, 11, 26);

const row = {
  id: 'P1', version: 1, state: 'open' as const, supplier: { id: 'S1', name: 'Example Supply' }, typedSupplier: null,
  poNumber: 'PO-2041', dueOn: '', lines: 1, useAt: ['Branch A', 'Branch B'], owed: 4, lastSlip: { at: 0, receivedOn: '2026-12-19' },
};
const receiverList: List = { kind: 'receiver', levels: ['receive'], rows: [row] };
const fullList: List = { kind: 'full', levels: ['edit'], rows: [{ ...row, total: { amount: '8420', currency: 'GBP' } }, { ...row, id: 'P2', poNumber: '', total: null }] };

const line = {
  id: 'L1', number: '10', part: 'EX4100-48P', model: '', description: 'Switch, 48 port', useAt: 'Branch A', note: '', condition: 'new' as const,
  quantity: 6, received: 4, owed: 2, backorder: null, backorderDiffers: false,
};
const photo = { id: 'F2', name: 'Slip photo 1.jpg', media: 'image' as const, notChecked: false, size: 2048, addedAt: 0, deletedAt: null };
const base = {
  id: 'P1', version: 2, state: 'open' as const, supplier: { id: 'S1', name: 'Example Supply' }, typedSupplier: null,
  poNumber: 'PO-2041', deliverTo: 'Head office store', contact: '', orderedOn: '2026-12-03', dueOn: '', supplierOrder: 'SO-55120', reference: '',
  slips: [{ id: 'K1', number: '77310', shippedOn: '', receivedOn: '2026-12-19', carrier: '', units: 4, createdBy: 'U', createdAt: 0, voidedAt: null }],
  createdAt: 0, updatedAt: 0,
};
const receiver: ReceiverPurchase = { ...base, kind: 'receiver', lines: [line], files: [photo] };
const full: FullPurchase = {
  ...base,
  kind: 'full',
  priceVersion: 1,
  lines: [{ ...line, price: { amount: '980', currency: 'GBP', by: 'U', at: 0 } }],
  files: [
    { ...photo, id: 'F1', name: 'PO-2041.pdf', media: 'pdf', notChecked: true, kind: 'order', revision: 1 },
    { ...photo, kind: 'slip', revision: 1 },
  ],
};

const list = (l: List, mayGrant = false) => html(createElement(PurchaseList, { list: l, chip: 'all', mayGrant, onChip: noop, onOpen: noop, onNew: noop, onStart: noop, onAccess: noop, now }));
const page = (p: FullPurchase | ReceiverPurchase, levels: ('receive' | 'read' | 'edit')[], onReceive?: () => void) =>
  html(
    createElement(PurchaseDetail, {
      purchase: p,
      organisationName: 'Example Org',
      levels,
      busy: false,
      onBack: noop,
      onEdit: noop,
      onReceive,
      onLine: noop,
      onTurn: noop,
      onEmptyContact: noop,
      files: createElement(Files, { organisation: 'O', purchase: p, levels, onAnswered: noop }),
    }),
  );

const PRICE_WORDS = /Total|Each|GBP|980|Price (each|<)|price each/;

describe('the list', () => {
  it('gives a receiver no Total column and no way to add or grant', () => {
    const out = list(receiverList);
    expect(out).not.toMatch(PRICE_WORDS);
    expect(out).not.toMatch(/New purchase|Who can see/);
    expect(out).toContain('4 owed');
    expect(out).toContain('19 Dec');
    expect(out).toContain('Branch A, Branch B');
  });

  it('gives Edit totals with their currency, and Not known where there is none', () => {
    const out = list(fullList);
    expect(out).toContain('8,420.00 GBP');
    expect(out).toContain('Not known');
    expect(out).toContain('No PO yet');
    expect(out).toContain('New purchase');
    expect(out).not.toContain('Who can see');
    expect(list(fullList, true)).toContain('Who can see purchases');
  });

  it('gives Read the totals and nothing to change', () => {
    const out = list({ ...fullList, levels: ['read'] });
    expect(out).toContain('Total');
    expect(out).not.toMatch(/New purchase/);
  });

  it('counts the chips', () => {
    expect(list(receiverList)).toMatch(/Still owed <span class="work__count">1<\/span>.*All here <span class="work__count">0<\/span>/);
  });
});

describe('one purchase', () => {
  it('offers Print the order to Read and Edit, never to a receiver', () => {
    expect(page(receiver, ['receive'], noop)).not.toContain('Print the order');
    expect(page(full, ['read'])).toContain('Print the order');
    expect(page(full, ['edit'])).toContain('Print the order');
  });

  it('shows a receiver the sentence, and no price column, total, order file or count of hidden files', () => {
    const out = page(receiver, ['receive']);
    expect(out).toContain(RECEIVER_SENTENCE);
    expect(out).not.toMatch(PRICE_WORDS);
    expect(out).not.toMatch(/\.pdf|(?<!aria-)hidden|Order file|>Edit<|Change line|Add a line|Void|Close this/);
    expect(out).toContain('2 owed');
    expect(out).toContain('Slip 77310');
    expect(out).toContain('Slip photo 1.jpg');
    expect(out).toContain('Add a slip photo');
    // Nothing passes the receiving step yet, so there is no button for it.
    expect(out).not.toContain('Receive a slip');
    expect(page(receiver, ['receive'], noop)).toContain('Receive a slip');
  });

  it('shows Edit the prices, the files and the acts', () => {
    const out = page(full, ['edit']);
    expect(out).not.toContain(RECEIVER_SENTENCE);
    expect(out).toContain('980.00 GBP');
    expect(out).toContain('5,880.00 GBP');
    expect(out).toContain('PO-2041.pdf · Not checked');
    expect(out).toContain('3 Dec 2026');
    expect(out).toContain('SO-55120');
    expect(out).toMatch(/>Edit</);
    expect(out).toContain('Void this purchase');
  });

  it('shows Read the prices with nothing to change', () => {
    const out = page(full, ['read']);
    expect(out).toContain('980.00 GBP');
    expect(out).not.toMatch(/>Edit<|Add a line|Add a file|Change files|Void/);
  });

  it('takes no new lines once closed, and only the contact once void', () => {
    const closed = page({ ...full, state: 'closed' }, ['edit']);
    expect(closed).not.toContain('Add a line');
    expect(closed).toContain('Open it again');
    const voided = page({ ...full, state: 'voided', contact: 'Front desk' }, ['edit']);
    expect(voided).not.toMatch(/>Edit<|Change line|Open it again|Void this|Add a file/);
    expect(voided).toContain('Empty the contact line');
  });

  it('never says orders', () => {
    for (const out of [page(full, ['edit']), page(receiver, ['receive']), list(fullList)]) expect(out).not.toMatch(/\bOrders\b|—/);
  });
});

describe('forms', () => {
  it('asks what a file is and whether it shows prices with nothing chosen', () => {
    const out = html(createElement(Files, { organisation: 'O', purchase: full, levels: ['edit'], onAnswered: noop, start: 'add' }));
    expect(out).toContain('What is it?');
    expect(out).not.toMatch(/checked=""/);
    const theirs = html(createElement(Files, { organisation: 'O', purchase: receiver, levels: ['receive'], onAnswered: noop, start: 'add' }));
    expect(theirs).toContain('Does it show prices?');
    expect(theirs).not.toMatch(/checked=""|What is it\?|An order file|\.pdf/);
    expect(theirs).toContain('accept="image/*"');
  });

  it('keeps a file name within the server’s length and keeps its ending', () => {
    expect(fitName('a.pdf')).toBe('a.pdf');
    const long = fitName(`${'x'.repeat(200)}.pdf`);
    expect(long).toHaveLength(120);
    expect(long.endsWith('.pdf')).toBe(true);
  });

  it('shows what was typed again, not what the record holds', () => {
    const memory = newMemory();
    memory.drafts.set('edit:P1', { draft: { ...draftOf(full), reference: 'typed but not saved' }, base: draftOf(full), version: 2 });
    const out = html(createElement(PurchaseEditor, { organisation: 'O', purchase: full, memory, onSaved: noop, onCancel: noop, onOpen: noop }));
    expect(out).toContain('typed but not saved');
  });

  it('starts a new line in the currency the others use, and points out a price in words receivers read', () => {
    expect(lineDraft(full, null)).toMatchObject({ currency: 'GBP', amount: '', quantity: '' });
    expect(lineDraft(full, 'L1')).toMatchObject({ part: 'EX4100-48P', quantity: '6', amount: '980' });
    const memory = newMemory();
    const draft = { ...lineDraft(full, 'L1'), description: 'Agreed £900' };
    memory.drafts.set('line:P1:L1', { line: 'L1', draft, base: lineDraft(full, 'L1'), version: 2, priceVersion: 1 });
    const out = html(createElement(LineEditor, { organisation: 'O', purchase: full, line: 'L1', memory, onAnswered: noop, onDone: noop }));
    expect(out).toContain('This looks like a price.');
  });
});

describe('who can see purchases', () => {
  const teams: Teams = {
    steward: true,
    teams: [{ id: 'T', slug: 'field', name: 'Field', members: [{ account: 'A', name: 'Ana', act: 'M1' }, { account: 'B', name: 'Ben', act: 'M2' }], leads: [], supervisors: [], roles: [], grants: [], mayStaff: true }],
    people: [{ account: 'A', name: 'Ana' }, { account: 'G', name: 'Gil' }],
    roles: [],
  };
  const grant: Grant = { act: 'x', subject: 'A', sort: 'person', name: 'Ana', level: ['read'], ends: 0, signedBy: 'G', at: 0, counts: true, ended: false, members: [] };
  const team: Grant = { ...grant, subject: 'T', sort: 'team', name: 'Field', level: ['receive'], members: [{ account: 'A', name: 'Ana', act: 'M1', covered: true }, { account: 'B', name: 'Ben', act: 'M2', covered: false }] };
  const view = (grants: Grant[], start?: { sort: 'person' | 'team'; subject: string }) =>
    html(createElement(AccessView, { grants, teams, me: 'S', busy: false, error: null, notice: null, onBack: noop, onSign: noop, start }));

  it('shows who, the level, by whom, and names a member a team’s grant does not cover', () => {
    const out = view([grant, team]);
    expect(out).toContain('Read');
    expect(out).toContain('Gil');
    expect(out).toContain('No end');
    expect(out).toContain('Not covered: Ben');
    expect(out).toContain('Sign again to include them');
  });

  it('marks a row that does not count or has ended, and offers no Take away for none', () => {
    expect(view([{ ...grant, counts: false }])).toContain('does not count');
    expect(view([{ ...grant, ended: true, ends: 10 }])).toContain('ended');
    const none = view([{ ...grant, level: [] }]);
    expect(none).toContain('No access');
    expect(none).not.toContain('Take away');
  });

  it('offers a team Receive and nothing else', () => {
    const out = view([], { sort: 'team', subject: 'T' });
    expect(out).toContain('Teams can be given Receive only.');
    expect(out).toContain('Ana, Ben');
    expect(out).not.toContain('type="checkbox"');
    expect(view([], { sort: 'person', subject: 'A' }).match(/type="checkbox"/g)).toHaveLength(3);
  });
});
