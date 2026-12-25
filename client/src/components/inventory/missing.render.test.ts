// ADR-0110: the write-off dialog, the Missing and Written off chips, and the marks. Made-up values only.

import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { fitCard } from '../../document/cards';
import { emptyDocument, type Document } from '../../document/model';
import { addStock, markMissing, setMissing, writeOff } from '../../document/stock';
import { viewOfAll } from '../../document/view';
import { OldPartAsk } from '../plans/OldPartAsk';
import { DEVICE_WORDS, deviceMenuItems, type MenuActions } from '../drawing/contextMenuItems';
import { FACETS, allColumns, deviceRows } from './kinds';
import { NO_WHERE, buildPlaceIndex } from './placeIndex';
import { filterRows, schemaFor } from './rowQuery';
import { buildSearchIndex, search, stockSearchRows } from './search';
import { StockPanel } from './StockPanel';
import { buildEstate, T0 } from './testFixture';
import { WriteOffDialog, type WriteOffTarget } from './WriteOffDialog';

const estate = () => {
  const e = buildEstate({
    site: 'HQ',
    racks: [{ label: 'Rack 2', row: 'Row A' }],
    devices: [
      { name: 'access-sw-07', rack: 'Rack 2', u: 12, role: 'switch', serial: 'DEMO-SW-0101' },
      { name: 'access-sw-08', rack: 'Rack 2', u: 14, role: 'switch', serial: 'DEMO-SW-0102' },
    ],
  });
  const doc = fitCard(e.doc, e.chassis['access-sw-07']!, '1', { model: 'DEMO-UPLINK', serial: 'DEMO-CARD-0001' }, { now: T0 });
  return { doc, chassis: e.chassis['access-sw-07']!, other: e.chassis['access-sw-08']! };
};

const dialog = (doc: Document, target: WriteOffTarget) => renderToStaticMarkup(createElement(WriteOffDialog, { doc, target, onApply: () => undefined, onClose: () => undefined }));

const panel = (doc: Document, focus?: string) =>
  renderToStaticMarkup(createElement(StockPanel, { doc, canDraw: true, applyDocChange: () => undefined, redact: async (t: string) => t, focus }));

const chip = (html: string, label: string) => new RegExp(`<button[^>]*class="([^"]*)"[^>]*>${label} <span class="stock__count">(\\d+)</span>`).exec(html);

describe('the write-off dialog', () => {
  it('says what leaves, chooses no reason and waits for one', () => {
    const { doc, chassis } = estate();
    const html = dialog(doc, { kind: 'device', chassisId: chassis });
    expect(html).toContain('Write off access-sw-07?');
    expect(html).toContain('It leaves Rack 2. The record stays under Written off, with its serial and history.');
    for (const reason of ['Broken', 'Lost', 'Stolen', 'Sold', 'Recycled', 'Sent back']) expect(html).toContain(`>${reason}</button>`);
    expect(html).not.toContain('aria-pressed="true"');
    expect(html).toContain('Data wiped before it left?');
    expect(html).toContain('Note, if you want one');
    expect(html).toContain('Keep it');
    expect(html).toMatch(/<button[^>]*disabled=""[^>]*>Write it off<\/button>/);
    expect(html).toContain('DEMO-CARD-0001');
    expect(html).toContain('<option value="with" selected="">Write off with it</option>');
    expect(html).toContain('Keep as a spare');
  });

  it('asks nothing about why when the device is kept as a spare', () => {
    const { doc, chassis } = estate();
    const html = dialog(doc, { kind: 'device', chassisId: chassis, keep: true });
    expect(html).toContain('Take out access-sw-07 and keep it as a spare?');
    expect(html).not.toContain('>Broken</button>');
    expect(html).not.toContain('disabled=""');
  });

  it('keeps the note a spare already has', () => {
    const made = addStock(emptyDocument(), { part: 'device', model: 'DEMO-24P', serial: 'DEMO-SW-0201', note: 'Power supply failed twice' });
    const html = dialog(made.doc, { kind: 'item', itemId: made.ids[0]! });
    expect(html).toContain('value="Power supply failed twice"');
    expect(html).toContain('Write off DEMO-24P DEMO-SW-0201?');
  });

  it('is offered beside Remove device', () => {
    const actions = { onSelect: () => undefined, onRemoveDevice: () => undefined, onWriteOff: () => undefined } as MenuActions;
    const labels = deviceMenuItems('chassis:x', actions, { inPanel: true }).map((i) => i.label);
    expect(labels.slice(-3)).toEqual([DEVICE_WORDS.keepSpare, DEVICE_WORDS.writeOff, DEVICE_WORDS.remove]);
  });

  it('a swap asks where the old part goes with nothing chosen', () => {
    const html = renderToStaticMarkup(createElement(OldPartAsk, { what: 'optic DEMO-OPT-0001', onDone: () => undefined, onCancel: () => undefined }));
    expect(html).toContain('Where does the old optic DEMO-OPT-0001 go?');
    for (const word of ['Keep as a spare', 'Send for repair', 'Write off']) expect(html).toContain(`>${word}</button>`);
    expect(html).not.toContain('aria-pressed="true"');
    expect(html).toMatch(/<button[^>]*disabled=""[^>]*>Mark done<\/button>/);
  });
});

describe('the On hand chips', () => {
  const stocked = () => {
    const made = addStock(emptyDocument(), [
      { part: 'device', model: 'DEMO-48P', serial: 'DEMO-SW-0301' },
      { part: 'device', model: 'DEMO-48P', serial: 'DEMO-SW-0302' },
      { part: 'device', model: 'DEMO-48P', serial: 'DEMO-SW-0303', condition: 'refurbished' },
    ]);
    const off = writeOff(made.doc, made.ids[1]!, { reason: 'sold' });
    return { doc: off, ids: made.ids };
  };

  it('counts written off and shows Missing in the warning colour only when there is something to find', () => {
    const { doc, ids } = stocked();
    const before = panel(doc);
    expect(chip(before, 'Written off')![2]).toBe('1');
    expect(chip(before, 'Missing')![1]).not.toContain('stock__chip--warn');
    expect(before).toContain('Refurbished');
    const after = panel(markMissing(doc, ids[0]!, { since: '2026-12-01' }));
    expect(chip(after, 'Missing')![2]).toBe('1');
    expect(chip(after, 'Missing')![1]).toContain('stock__chip--warn');
    expect(chip(after, 'On hand')![2]).toBe('1');
  });

  it('says why a written-off item went, and offers only to bring it back', () => {
    const { doc, ids } = stocked();
    const html = panel(doc, ids[1]!);
    expect(html).toContain('Written off: sold');
    expect(html).toContain('Bring it back');
    expect(html).not.toContain('Send for repair');
  });

  it('lists fitted things not found under Missing, with where each was', () => {
    const { doc, other } = estate();
    const made = addStock(setMissing(doc, other, '2026-12-02'), { part: 'optic', serial: 'DEMO-OPT-0007' });
    const html = panel(markMissing(made.doc, made.ids[0]!, { since: '2026-12-03' }), made.ids[0]!);
    expect(chip(html, 'Missing')![2]).toBe('2');
    expect(html).toContain('Fitted, not found');
    expect(html).toContain('Rack 2 · U14');
    expect(html).toContain('Not found since 2026-12-02');
    expect(html).toContain('Found it');
  });
});

describe('the device list and find', () => {
  const rowsOf = (doc: Document) => {
    const view = viewOfAll(doc, []);
    return deviceRows(doc, view, [], buildPlaceIndex(doc, view));
  };

  it('marks a device not found, and the filter line knows state, missing and condition', () => {
    const { doc, other } = estate();
    const rows = rowsOf(setMissing(doc, other, '2026-12-02'));
    expect(rows.filter((r) => r.mark).map((r) => [r.title, r.mark!.words, r.mark!.title])).toEqual([['access-sw-08', 'Not found', 'Not found since 2026-12-02']]);
    const schema = schemaFor('devices', allColumns('devices', []), FACETS.devices);
    const titles = (q: string) => filterRows(rows, schema, q).rows.map((r) => r.title);
    expect(titles('state:missing')).toEqual(['access-sw-08']);
    expect(titles('state:fitted')).toEqual(['access-sw-07']);
    expect(titles('missing>2026-12-01')).toEqual(['access-sw-08']);
    expect(titles('condition:used')).toEqual([]);
  });

  it('finds a written-off serial and says so', () => {
    const made = addStock(emptyDocument(), { part: 'device', model: 'DEMO-48P', serial: 'DEMO-SW-0101' });
    const doc = writeOff(made.doc, made.ids[0]!, { reason: 'recycled' });
    const view = viewOfAll(doc, []);
    const ix = buildSearchIndex({ devices: [], ports: [], racks: [], cables: [], idx: buildPlaceIndex(doc, view), stock: stockSearchRows(doc) });
    const out = search(ix, 'DEMO-SW-0101', NO_WHERE);
    expect(out.jump?.row.key).toBe(made.ids[0]);
    expect(out.jump?.why).toBe('its serial number; written off');
  });
});
