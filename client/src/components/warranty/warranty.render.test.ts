import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { parseWarranties, type WarrantyItem, type WarrantyPage } from '../../api/warranties';
import { NOTICE_KINDS, type MyMail } from '../../api/mail';
import { utf8 } from '../../crypto/bytes';
import { setFieldValue, type FieldDefView } from '../../document/fields';
import { emptyDocument, type Document } from '../../document/model';
import { addStock, copyWarrantyDates, type NewStock } from '../../document/stock';
import { MailSettingsView } from '../account/MailSettings';
import { WarrantyField } from '../drawing/WarrantyField';
import { STARTER_FIELDS, StockPanel } from '../inventory/StockPanel';
import { scanHash, spareHash } from '../phone/scan';
import { WarrantyCopyOffer } from './WarrantyCopyOffer';
import { WarrantyList, warrantyTitle } from './WarrantiesSection';
import { daysUntil, endsWords, soonWords, today, warrantyLine } from './words';

// What the warranty screens say (ADR-0110), rendered to a string as the other component tests here are.

const noop = () => undefined;

describe('the words', () => {
  it('count whole days, and say "soon" only within 30 days or once ended', () => {
    expect(daysUntil('2027-01-07', '2026-12-26')).toBe(12);
    expect(endsWords('2027-01-07', '2026-12-26')).toBe('Ends in 12 days');
    expect(endsWords('2026-12-27', '2026-12-26')).toBe('Ends in 1 day');
    expect(endsWords('2026-12-26', '2026-12-26')).toBe('Ends today');
    expect(endsWords('2026-12-23', '2026-12-26')).toBe('Ended 3 days ago');
    expect(soonWords('2027-01-25', '2026-12-26')).toBe('Ends in 30 days');
    expect(soonWords('2027-01-26', '2026-12-26')).toBe('');
    expect(soonWords('2026-10-01', '2026-12-26')).toBe('Ended 86 days ago');
    expect(warrantyLine('2027-03-19', '2026-12-26')).toBe('Warranty ends 19 Mar 2027');
    expect(warrantyLine('2026-03-19', '2026-12-26')).toBe('Warranty ended 19 Mar 2026');
  });
});

const item = (over: Partial<WarrantyItem>): WarrantyItem => ({
  design: 'D1',
  designName: 'Branch A',
  element: 'stock-item:1',
  kind: 'spare',
  open: 'stock-item:1',
  name: 'EX2300-24P',
  model: 'EX2300-24P',
  place: 'Comms cupboard, bin 2',
  end: '2027-01-07',
  ...over,
});
const page = (over: Partial<WarrantyPage> = {}): WarrantyPage => ({ items: [], next: null, designs: 2, behind: 0, ...over });
const list = (p: WarrantyPage) => renderToStaticMarkup(createElement(WarrantyList, { page: p, on: '2026-12-26', more: noop }));

describe('Warranties ending', () => {
  it('shows each item with its place, design, date and how long is left', () => {
    const out = list(page({ items: [item({}), item({ element: 'chassis-device', kind: 'device', name: 'core-sw1', designName: null, end: '2026-12-23' })] }));
    for (const words of ['EX2300-24P', 'Comms cupboard, bin 2', 'Branch A', '7 Jan 2027', 'Ends in 12 days', 'core-sw1', 'Unnamed design', 'Ended 3 days ago']) expect(out).toContain(words);
    expect(out.match(/data-testid="warranty-row"/g)).toHaveLength(2);
    expect(out).not.toContain('Show more');
    expect(out).not.toContain('still being brought up to date');
  });

  it('names a card or power supply by its slot', () => {
    expect(warrantyTitle(item({ kind: 'power_supply', name: 'PSU0', model: 'PWR-1' }))).toBe('Power supply PSU0');
    expect(warrantyTitle(item({ kind: 'card', name: '1', model: '' }))).toBe('Card 1');
    expect(warrantyTitle(item({ kind: 'card', name: '4 x QSFP28' }))).toBe('4 x QSFP28');
    expect(warrantyTitle(item({ name: '', model: '' }))).toBe('Spare');
  });

  it('says when there is nothing, when there is more, and when a design is behind', () => {
    expect(list(page())).toContain('No warranties ending.');
    const out = list(page({ items: [item({})], next: ['2027-01-07', 'D1', 'stock-item:1', 'stock-item:1'], behind: 1 }));
    expect(out).toContain('Show more');
    expect(out).toContain('still being brought up to date');
  });

  it('reads the route’s answer, with and without a next page', () => {
    const wire = { items: [item({})], next: null, designs: 2, behind: 0 };
    expect(parseWarranties(utf8(JSON.stringify(wire)))).toEqual(wire);
    expect(parseWarranties(utf8(JSON.stringify({ ...wire, next: ['a', 'b', 'c', 'd'] }))).next).toEqual(['a', 'b', 'c', 'd']);
    expect(() => parseWarranties(utf8(JSON.stringify({ ...wire, next: ['a'] })))).toThrow();
    expect(() => parseWarranties(utf8(JSON.stringify({ ...wire, items: [{ ...item({}), kind: 'optic' }] })))).toThrow();
  });
});

const DEF: FieldDefView = { id: '01ARZ3NDEKTSV4RRFFQ69G5FB1', appliesTo: 'part', name: 'Warranty end', type: 'date', choices: [], version: 1, createdBy: '', archived: false };

function withCustom(n: number): Document {
  const rows: NewStock[] = Array.from({ length: n }, (_, i) => ({ part: 'optic', serial: `DEMO-${i}` }));
  const added = addStock(emptyDocument(), rows);
  return added.ids.reduce((doc, id) => setFieldValue(doc, id, DEF.id, '2027-01-01', [DEF]), added.doc);
}

const offer = (doc: Document, canDraw: boolean) => renderToStaticMarkup(createElement(WarrantyCopyOffer, { doc, defs: [DEF], canDraw, apply: noop }));
const panel = (doc: Document, canDraw: boolean, focus?: string, defs: readonly FieldDefView[] = []) =>
  renderToStaticMarkup(createElement(StockPanel, { doc, canDraw, applyDocChange: noop, redact: async (t: string) => t, fieldDefs: defs, createField: async () => undefined, focus }));

describe('the copy across offer', () => {
  it('counts what is left to copy, needs Draw, and goes once copied', () => {
    expect(offer(withCustom(2), true)).toContain('Copy 2 dates into Warranty ends');
    expect(offer(withCustom(1), true)).toContain('Copy 1 date into Warranty ends');
    expect(offer(withCustom(2), false)).toBe('');
    expect(offer(copyWarrantyDates(withCustom(2), [DEF]), true)).toBe('');
    expect(panel(withCustom(2), true, undefined, [DEF])).toContain('Copy 2 dates into Warranty ends');
  });

  it('is not made again by the starter fields', () => {
    expect(STARTER_FIELDS.map((f) => f.name)).toEqual(['Price', 'Supplier', 'Order number']);
  });
});

describe('a spare’s page', () => {
  const day = (offset: number) => new Date(Date.parse(`${today()}T00:00:00Z`) + offset * 86_400_000).toISOString().slice(0, 10);

  it('lets someone who can draw edit the date, and says when it is close or past', () => {
    const added = addStock(emptyDocument(), { part: 'device', model: 'EX2300-24P', warrantyEnd: day(12) });
    const out = panel(added.doc, true, added.ids[0]);
    expect(out).toContain('type="date"');
    expect(out).toContain(`value="${day(12)}"`);
    expect(out).toContain('Ends in 12 days');
    expect(out).toContain('Clear the warranty date');
    const far = addStock(emptyDocument(), { part: 'device', warrantyEnd: day(200) });
    expect(panel(far.doc, true, far.ids[0])).not.toContain('warranty-soon');
  });

  it('shows a reader the date in words, without a field', () => {
    const added = addStock(emptyDocument(), { part: 'device', model: 'EX2300-24P', warrantyEnd: day(-3) });
    const out = panel(added.doc, false, added.ids[0]);
    expect(out).toContain('Warranty ended');
    expect(out).toContain('Ended 3 days ago');
    expect(out).not.toContain('type="date"');
  });

  it('says an optic loses its date when it is fitted', () => {
    const added = addStock(emptyDocument(), { part: 'optic', warrantyEnd: day(100) });
    expect(panel(added.doc, true, added.ids[0])).toContain('nowhere to keep a warranty date');
    const card = addStock(emptyDocument(), { part: 'card', warrantyEnd: day(100) });
    expect(panel(card.doc, true, card.ids[0])).not.toContain('nowhere to keep');
  });

  it('is opened by its own address, as the Work list opens it', () => {
    const added = addStock(emptyDocument(), { part: 'device' });
    expect(spareHash(added.doc, added.ids[0]!)).toContain(encodeURIComponent(added.ids[0]!));
    expect(spareHash(added.doc, 'stock-item:01ARZ3NDEKTSV4RRFFQ69G5FZZ')).toBeNull();
    // A spare has no label row, so a scan is unchanged.
    expect(scanHash(added.doc, added.ids[0]!)).toBeNull();
  });
});

describe('the field in the device editor', () => {
  const field = (end: string | undefined, writer: boolean) => renderToStaticMarkup(createElement(WarrantyField, { id: 'chassis:1', end, actions: writer ? ({ onEdit: noop } as never) : ({} as never) }));

  it('is shown to a reader only when set, and to a writer always', () => {
    expect(field(undefined, false)).toBe('');
    expect(field(undefined, true)).toContain('Warranty ends');
    expect(field('2027-03-19', false)).toContain('19 Mar 2027');
    expect(field('2027-03-19', false)).not.toContain('Clear');
    expect(field('2027-03-19', true)).toContain('Clear');
  });
});

describe('the mail setting', () => {
  it('offers "A warranty is ending" three ways, with a line saying whom and when it covers', () => {
    const data: MyMail = {
      address: 'sam@example.org',
      addressSource: 'sign_in',
      pending: null,
      pendingUntilUnix: null,
      choices: Object.fromEntries(NOTICE_KINDS.map((k) => [k, 'digest'])) as MyMail['choices'],
      digestHourUtc: 7,
      links: true,
    };
    const out = renderToStaticMarkup(createElement(MailSettingsView, { data, busy: false, note: null, refusal: null, onAdd: noop, onForget: noop, onChoose: noop, onHour: noop }));
    expect(out).toContain('A warranty is ending');
    expect(out).toContain('Items in designs you can draw in, 30 days and 7 days before the end.');
    expect(out.match(/name="account-mail-warranty_ending"/g)).toHaveLength(3);
  });
});
