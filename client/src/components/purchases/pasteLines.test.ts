// "Paste the lines" without a browser. The rows are what a supplier's spreadsheet copies as, with
// made-up values; `receiving.engine.test.ts` puts them through the real gate.

import { describe, expect, it } from 'vitest';

import type { ReceiverLine } from '../../api/purchases';
import { applyPlan, planSlip, readTable } from './pasteLines';
import { newItem, newSlipDraft, newTally, type SlipDraft } from './receiving';

const line = (id: string, number: string, part: string, model = ''): ReceiverLine => ({
  id, number, part, model, description: '', useAt: '', note: '', condition: 'new', quantity: 6, received: 0, owed: 6, backorder: null, backorderDiffers: false,
});
const lines = [line('L10', '10', 'EX4100-48P'), line('L20', '20', 'EX2300-24P'), line('L30', '30', 'SFP-10G-SR'), line('L40', '40', 'SFP-10G-SR'), line('L50', '50', '', 'QFX-DEMO-32')];

const draft = (patch: Partial<SlipDraft> = {}): SlipDraft => ({ ...newSlipDraft('R', '2026-12-19', false), ...patch });

const tsv = (...rows: string[][]) => rows.map((r) => r.join('\t')).join('\n');

function plan(text: string, d = draft(), on = lines, skip: number[] = []) {
  const found = readTable(text)!;
  return planSlip(found.table[0]!, found.table, found.above, new Set(skip), d, on);
}

const HEAD = ['Line', 'Part number', 'Description', 'Condition', 'Qty shipped', 'Back order', 'Serial numbers'];
const onLine = (p: ReturnType<typeof plan>, id: string) => p.changes.find((c) => 'line' in c.at && c.at.line.id === id);

describe('finding the table', () => {
  it('starts at the row of headings, under an address', () => {
    const found = readTable(`Northwind Stores, 1 Example Street\nPacking slip 77310\n${tsv(['Part', 'Qty'], ['EX4100-48P', '2'])}`)!;
    expect(found.above).toBe(2);
    expect(found.table).toEqual([['Part', 'Qty'], ['EX4100-48P', '2']]);
  });

  it('reads nothing without headings', () => {
    expect(readTable(tsv(['10', 'EX4100-48P', '2']))).toBeNull();
    expect(readTable('Qty,Serial\n2,DEMO-1')).toBeNull();
    expect(readTable('')).toBeNull();
  });

  it('reads CSV with quoted serials', () => {
    const p = plan('Part,Shipped,Serials\nEX4100-48P,2,"DEMO-SW-0201, DEMO-SW-0202"');
    expect(onLine(p, 'L10')).toMatchObject({ count: '2', serials: ['DEMO-SW-0201', 'DEMO-SW-0202'] });
  });
});

describe('matching rows to the order', () => {
  it('matches by line number and part together, or by part when one line has it', () => {
    const p = plan(tsv(HEAD, ['40', 'SFP-10G-SR', '', '', '3', '', ''], ['', 'EX4100-48P', '', '', '2', '1', ''], ['99', 'ex2300-24p', '', '', '1', '', '']));
    expect(onLine(p, 'L40')!.count).toBe('3');
    expect(onLine(p, 'L30')).toBeUndefined();
    expect(onLine(p, 'L10')).toMatchObject({ count: '2', toCome: '1' });
    expect(onLine(p, 'L20')!.notes).toContain('Matched by part number: the paste says line 99, the order says line 20.');
  });

  it('matches a line that has only a model', () => {
    expect(onLine(plan(tsv(['Part', 'Qty'], ['QFX-DEMO-32', '1'])), 'L50')!.count).toBe('1');
  });

  it('says so, and places nothing, when two lines have the part and the row names neither', () => {
    const p = plan(tsv(HEAD, ['', 'SFP-10G-SR', 'Optic', '', '10', '', '']));
    expect(p.changes).toEqual([]);
    expect(p.left).toContain('Row 2: SFP-10G-SR is on lines 30 and 40 and the row does not say which.');
    expect(applyPlan(draft(), p)).toEqual({ lines: {}, items: [] });
  });

  it('does not match by line number alone', () => {
    const p = plan(tsv(['Line', 'Description', 'Qty'], ['10', 'Switch', '2']));
    expect(p.changes).toEqual([]);
    expect(p.left).toContain('Row 2: it has no part number, so it was not matched to line 10.');
  });

  it('makes a row that matches no line an item not on the order', () => {
    const p = plan(tsv(HEAD, ['60', 'PSU-600-AC', 'Power supply', 'Refurb', '2', '', 'DEMO-PSU-0001 DEMO-PSU-0002']));
    const got = applyPlan(draft(), p);
    expect(got.items).toEqual([{ ...newItem('1'), number: '60', part: 'PSU-600-AC', description: 'Power supply', condition: 'refurbished', count: '2', serials: 'DEMO-PSU-0001\nDEMO-PSU-0002' }]);
    expect(got.lines).toEqual({});
  });

  it('puts one row a serial together on its line', () => {
    const p = plan(tsv(['Line', 'Part', 'Serial'], ['10', 'EX4100-48P', 'DEMO-SW-0201'], ['10', 'EX4100-48P', 'DEMO-SW-0202']));
    expect(p.changes).toHaveLength(1);
    // No count column: the count follows the serials, as typing them does.
    expect(p.changes[0]).toMatchObject({ count: null, serials: ['DEMO-SW-0201', 'DEMO-SW-0202'], rows: [2, 3] });
  });

  it('replaces the empty item a slip that starts a purchase begins with', () => {
    const p = plan(tsv(['Part', 'Qty'], ['EX4100-48P', '2']), draft({ items: [newItem('1')] }), []);
    expect(applyPlan(draft({ items: [newItem('1')] }), p).items.map((i) => [i.part, i.count])).toEqual([['EX4100-48P', '2']]);
  });
});

describe('what is left out, and said', () => {
  it('never keeps a price or a licence key, and names every column it did not read', () => {
    const p = plan(
      tsv(
        ['Part', 'Description', 'Qty', 'Unit price', 'Total', 'Licence key', 'Ship to', 'Qty ordered'],
        ['PSU-600-AC', 'Power supply £980.00', '2', '980.00', '1,960.00', 'ABCDE-12345', 'A. Person', '2'],
        ['', '', 'Total', '', '1,960.00', '', '', ''],
      ),
    );
    const got = applyPlan(draft(), p);
    expect(JSON.stringify(got)).not.toMatch(/980|1,960|ABCDE|Person/);
    expect(got.items[0]).toMatchObject({ part: 'PSU-600-AC', description: '', count: '2' });
    expect(p.left).toEqual([
      'The column “Unit price” was not read: it holds money, and pasting never keeps a price.',
      'The column “Total” was not read: it holds money, and pasting never keeps a price.',
      'The column “Licence key” was not read. A licence key is not a serial, and Purchases does not keep one.',
      'The column “Ship to” was not read.',
      'The column “Qty ordered” was not read.',
      'Row 2: the description looks as if it holds a price, so it was left out.',
      'Row 3: it looks like a total, so it was not brought in.',
    ]);
  });

  it('says what it could not read in a cell, and never files it elsewhere', () => {
    const p = plan(tsv(['Part', 'Description', 'Condition', 'Qty', 'Serial'], ['PSU-600-AC', 'x'.repeat(201), 'B-stock', 'two', 'N/A']));
    expect(p.changes).toEqual([]);
    expect(p.left).toEqual([
      'Row 2: the description is longer than 200 characters, so it was left out.',
      'Row 2: the condition “B-stock” is not New, Refurbished or Used, so it was left out.',
      'Row 2: “N/A” has no digit in it, so it was not read as a serial.',
      'Row 2: the shipped count could not be read, so it was left out.',
      'Row 2: it gives no shipped count, back order or serial, so it was not brought in.',
    ]);
  });

  it('does not take what the gate hid as a part number or a serial', () => {
    const p = plan(tsv(['Part', 'Qty', 'Serial'], ['<word>', '1', 'DEMO-1'], ['EX4100-48P', '2', 'DEMO-2 <REDACTED:password>']));
    expect(onLine(p, 'L10')!.serials).toEqual(['DEMO-2']);
    expect(p.left).toContain('Row 2: the part number reads like a password or key, so it was left out.');
    expect(p.left).toContain('Row 3: something in the serials reads like a password or key, so it was left out.');
  });

  it('leaves out an unticked row', () => {
    const p = plan(tsv(['Part', 'Qty'], ['EX4100-48P', '2']), draft(), lines, [1]);
    expect(p.changes).toEqual([]);
    expect(p.left).toContain('Row 2: not ticked, so it was not brought in.');
  });
});

describe('counts already typed', () => {
  const typed = draft({
    lines: { L10: { ...newTally(), count: '3', serials: 'DEMO-SW-0001 DEMO-SW-0002', toCome: '3' } },
    items: [{ ...newItem('4'), part: 'PSU-600-AC', count: '1' }],
  });

  it('says what will be replaced before it is', () => {
    const p = plan(tsv(HEAD, ['10', 'EX4100-48P', '', '', '4', '2', 'DEMO-SW-0201'], ['', 'PSU-600-AC', '', '', '2', '', '']), typed);
    expect(onLine(p, 'L10')!.notes).toEqual([
      'Replaces the count you typed, 3.',
      'Replaces the 2 serials already there: DEMO-SW-0001, DEMO-SW-0002.',
      'Replaces the 3 you typed as still to come.',
      '1 serial for a count of 4.',
    ]);
    const item = p.changes.find((c) => 'item' in c.at)!;
    expect(item.notes).toEqual(['Replaces the count you typed, 1.']);
    const got = applyPlan(typed, p);
    expect(got.lines.L10).toMatchObject({ count: '4', serials: 'DEMO-SW-0201', toCome: '2' });
    // The typed item is changed, not added again.
    expect(got.items.map((i) => [i.key, i.count])).toEqual([['4', '2']]);
  });

  it('keeps what the paste says nothing about', () => {
    const p = plan(tsv(['Part', 'Serial'], ['EX4100-48P', 'DEMO-SW-0201']), typed);
    expect(applyPlan(typed, p).lines.L10).toMatchObject({ count: '3', serials: 'DEMO-SW-0201', toCome: '3' });
    expect(onLine(p, 'L10')!.notes).toContain('The count you typed, 3, stays.');
  });
});
