// Correcting what was on a slip, without a browser: which ids stay, what is sent, what is kept
// when the slip changed underneath, and why it cannot be changed. All values are made up.

import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { parseSlipContents, type ReceiverLine, type SlipContents, type SlipUnit } from '../../api/purchases';
import { utf8 } from '../../crypto/bytes';
import { buildCorrection, changesNothing, heldWords, rebaseUnits, talliesOf } from './correction';
import { newMemory } from './memory';
import { newTally } from './receiving';
import { Slips, whyNoChange } from './Slips';

const line = (id: string, number: string): ReceiverLine => ({
  id, number, part: 'EX4100-48P', model: '', description: '', useAt: '', note: '', condition: 'new', quantity: 6, received: 0, owed: 6, backorder: null, backorderDiffers: false,
});
const lines = [line('L10', '10'), line('L20', '20')];
const unit = (id: string, on: string, serial: string, patch: Partial<SlipUnit> = {}): SlipUnit => ({ id, line: on, serial, state: 'waiting', claimed: false, design: null, node: null, checked: false, placedMine: false, ...patch });
const contents = (units: SlipUnit[], backorders: SlipContents['backorders'] = []): SlipContents => ({ units, backorders });
const held = contents([unit('U1', 'L10', 'DEMO-1'), unit('U2', 'L10', 'DEMO-2'), unit('U3', 'L10', ''), unit('U4', 'L20', 'DEMO-4')], [{ line: 'L10', count: 2 }]);

const typed = (patch: Record<string, Partial<ReturnType<typeof newTally>>>) => {
  const all = talliesOf(held);
  for (const [id, p] of Object.entries(patch)) all[id] = { ...(all[id] ?? newTally()), ...p };
  return all;
};
const sent = (patch: Parameters<typeof typed>[0]) => buildCorrection(typed(patch), held, lines);

describe('which units stay', () => {
  it('sends the slip as it is, with every id, when nothing is typed', () => {
    const got = sent({});
    expect(got.units).toEqual([{ id: 'U1', line: 'L10', serial: 'DEMO-1' }, { id: 'U2', line: 'L10', serial: 'DEMO-2' }, { id: 'U3', line: 'L10', serial: '' }, { id: 'U4', line: 'L20', serial: 'DEMO-4' }]);
    // The back-order count goes too: one left out would be emptied.
    expect(got.backorders).toEqual([{ line: 'L10', count: 2 }]);
    expect(changesNothing(got, held)).toBe(true);
  });

  it('keeps the id of a unit whose serial is corrected, and of one that moves line', () => {
    const fixed = sent({ L10: { serials: 'DEMO-1\nDEMO-2B' } });
    expect(fixed.units.slice(0, 3)).toEqual([{ id: 'U1', line: 'L10', serial: 'DEMO-1' }, { id: 'U2', line: 'L10', serial: 'DEMO-2B' }, { id: 'U3', line: 'L10', serial: '' }]);
    expect([fixed.added, fixed.removed, fixed.altered]).toEqual([0, 0, 1]);
    const moved = sent({ L10: { count: '2', serials: 'DEMO-1', none: 1 }, L20: { count: '2', serials: 'DEMO-4\nDEMO-2' } });
    expect(moved.units.find((u) => u.serial === 'DEMO-2')).toEqual({ id: 'U2', line: 'L20', serial: 'DEMO-2' });
    expect([moved.added, moved.removed, moved.altered]).toEqual([0, 0, 1]);
  });

  it('drops the box whose serial is taken out, not the last one', () => {
    const got = sent({ L10: { count: '2', serials: 'DEMO-2', none: 1 } });
    expect(got.units.map((u) => u.id)).toEqual(['U2', 'U3', 'U4']);
    expect(got.removed).toBe(1);
  });

  it('gives a new box no id, and counts a mismatch as the receiving page does', () => {
    const got = sent({ L10: { count: '5' }, L20: { count: '1', serials: 'DEMO-4\nDEMO-9' } });
    expect(got.problems).toEqual([]);
    expect(got.units.filter((u) => u.id === undefined)).toEqual([{ line: 'L10', serial: '' }, { line: 'L10', serial: '' }]);
    expect(got.units.map((u) => u.serial)).not.toContain('DEMO-9');
  });

  it('refuses a count that is no number, and a slip with nothing on it', () => {
    expect(sent({ L10: { count: 'six' } }).problems).toEqual(['The count on line 10 should be a whole number up to 1,000.']);
    expect(sent({ L10: { count: '0', serials: '', none: 0, toCome: '' }, L20: { count: '0', serials: '' } }).problems[0]).toContain('void the slip');
  });
});

describe('a slip that changed underneath', () => {
  const was = talliesOf(held);
  const now = talliesOf(contents([unit('U1', 'L10', 'DEMO-1'), unit('U4', 'L20', 'DEMO-4'), unit('U5', 'L20', 'DEMO-5')]));

  it('keeps what was typed, lets untouched lines follow, and names a line changed on both sides', () => {
    const got = rebaseUnits(typed({ L10: { serials: 'DEMO-1\nDEMO-7' } }), was, now);
    expect(got.lines.L10!.serials).toBe('DEMO-1\nDEMO-7');
    expect(got.lines.L20).toMatchObject({ count: '2', serials: 'DEMO-4\nDEMO-5' });
    expect(got.both).toEqual(['L10']);
  });

  it('says nothing when only one side changed a line', () => {
    expect(rebaseUnits(was, was, now).both).toEqual([]);
    expect(rebaseUnits(typed({ L20: { count: '3' } }), was, was).both).toEqual([]);
  });
});

describe('when it cannot be changed', () => {
  it('says why for a unit with a home, offered or claimed, and nothing for waiting ones', () => {
    expect(heldWords(held.units)).toBeNull();
    expect(heldWords([unit('U1', 'L10', '', { state: 'placed' })])).toContain('put into a design');
    expect(heldWords([unit('U1', 'L10', '', { state: 'gone' })])).toContain('put into a design');
    expect(heldWords([unit('U1', 'L10', '', { state: 'unsorted' })])).toContain('Unsorted');
    expect(heldWords([unit('U1', 'L10', '', { claimed: true })])).toContain('into a design now');
  });

  it('offers it to the person who recorded the slip and to Edit', () => {
    const slip = { id: 'K1', number: '77310', shippedOn: '', receivedOn: '', carrier: '', units: 4, createdBy: 'ROB', createdAt: 0, voidedAt: null };
    const open = { state: 'open' as const };
    expect(whyNoChange(open, slip, ['receive'], 'ROB')).toBeNull();
    expect(whyNoChange(open, slip, ['edit'], 'ANN')).toBeNull();
    expect(whyNoChange(open, slip, ['receive'], 'TIA')).toContain('the person who recorded this slip');
    expect(whyNoChange(open, { ...slip, voidedAt: 1 }, ['edit'], 'ANN')).toContain('void');
    const purchase = { kind: 'receiver' as const, id: 'P1', version: 1, state: 'open' as const, supplier: null, typedSupplier: 'Example Supply', poNumber: '', deliverTo: '', contact: '', orderedOn: '', dueOn: '', supplierOrder: '', reference: '', slips: [slip], lines, files: [], createdAt: 0, updatedAt: 0 };
    const rows = (me: string) => renderToStaticMarkup(createElement(Slips, { purchase, levels: ['receive'], acts: { organisation: 'O', organisationName: 'Example Org', me, memory: newMemory(), onAnswered: () => undefined, onOpen: () => undefined } }));
    expect(rows('ROB')).toContain('Counts and serials on Slip 77310');
    expect(rows('TIA')).not.toContain('Counts and serials');
  });

  it('reads where each unit is from the server’s slip', () => {
    const wire = { level: ['receive'], slip: { backorders: [{ line: 'L10', count: 2 }], units: [{ id: 'U1', line: 'L10', serial: 'DEMO-1', state: 'waiting', claimUntil: 1800000000 }] } };
    expect(parseSlipContents(utf8(JSON.stringify(wire)))).toEqual(contents([unit('U1', 'L10', 'DEMO-1', { claimed: true })], [{ line: 'L10', count: 2 }]));
  });
});
