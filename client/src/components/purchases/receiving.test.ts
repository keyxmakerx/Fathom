import { describe, expect, it } from 'vitest';

import type { ReceiverLine } from '../../api/purchases';
import { boxes, buildSlip, countLine, modelChoices, newItem, newSlipDraft, newTally, receiveBody, serialHints, serialState, serialsOf, startBody, twoModels, whatHappens, type SlipDraft, type Tally } from './receiving';
import { takeRead } from './ScanLine';

const line = (id: string, number: string, part: string, quantity: number | null, received = 0, description = ''): ReceiverLine => ({
  id, number, part, model: '', description, useAt: '', note: '', condition: 'refurbished', quantity, received, owed: quantity === null ? null : quantity - received, backorder: null, backorderDiffers: false,
});
const ten = line('L10', '10', 'EX4100-48P', 6);
const twenty = line('L20', '20', 'EX2300-24P', 5, 0, 'Switch EX2300-48P');
const tally = (patch: Partial<Tally>): Tally => ({ ...newTally(), ...patch });
const draft = (patch: Partial<SlipDraft> = {}): SlipDraft => ({ ...newSlipDraft('01ARZ3NDEKTSV4RRFFQ69G5FAV', '2026-12-19', false), number: '77310', ...patch });

describe('boxes and serials', () => {
  it('takes serials with spaces, commas or lines between, and leaves out what the gate took', () => {
    expect(serialsOf('DEMO-1  DEMO-2,DEMO-3\nDEMO-4 <word> <REDACTED:password>')).toEqual({ serials: ['DEMO-1', 'DEMO-2', 'DEMO-3', 'DEMO-4'], dropped: 2 });
  });

  it('warns about a count the serials do not match, and records the count', () => {
    const short = boxes(tally({ count: '3', serials: 'DEMO-1 DEMO-2' }));
    expect(serialState(short)).toEqual({ words: '2 of 3', tone: 'short' });
    expect(serialHints(short)).toEqual(['1 more to add, or say it is not on the box.']);
    const over = boxes(tally({ count: '1', serials: 'DEMO-1 DEMO-2' }));
    expect(serialState(over).words).toBe('2 for 1');
    expect(serialHints(over)[0]).toContain('DEMO-2 is left off');
    const built = buildSlip(draft({ lines: { L10: tally({ count: '3', serials: 'DEMO-1 DEMO-2' }) } }), [ten], false);
    expect(built.problems).toEqual([]);
    expect(built.units).toEqual([{ line: 'L10', serial: 'DEMO-1' }, { line: 'L10', serial: 'DEMO-2' }, { line: 'L10', serial: '' }]);
  });

  it('counts the serials when no count is typed, and "not on the box" answers the rest', () => {
    expect(boxes(tally({ serials: 'DEMO-1 DEMO-2' })).count).toBe(2);
    expect(boxes(tally({ serials: 'DEMO-1', none: 2 })).count).toBe(3);
    expect(serialState(boxes(tally({ count: '10', none: 'rest' })))).toEqual({ words: 'Counted, no serials', tone: 'muted' });
    expect(serialHints(boxes(tally({ count: '10', none: 'rest' })))).toEqual([]);
    expect(boxes(tally({ count: '1001' })).count).toBeNull();
  });

  it('says a serial that is there twice', () => {
    expect(serialHints(boxes(tally({ serials: 'demo-1 DEMO-1' })))).toContain('DEMO-1 is there twice.');
  });
});

describe('which model is in the box', () => {
  it('asks when the part number and the description name two', () => {
    expect(modelChoices(twenty).map((c) => [c.name, c.from])).toEqual([['EX2300-24P', ['part']], ['EX2300-48P', ['description']]]);
    for (const [a, b] of [['SFP-10G-SR', 'SFP-10G-LR'], ['SRX300', 'SRX340'], ['EX2300-24P', 'EX4100-48P'], ['PSU-600-AC', 'PSU-600-DC']] as const) expect(twoModels(a, b), `${a} ${b}`).toBe(true);
  });

  it('does not ask about one model said twice, or about words that only look like one', () => {
    for (const description of ['Switch, 48 port', 'EX4100-48P switch', 'for EX4100', 'RJ45 ports, 802.3af, 600W', '10G uplinks', 'CAT6A']) {
      expect(modelChoices({ part: 'EX4100-48P', model: '', description }), description).toEqual([]);
    }
    expect(twoModels('EX2300-24P-TAA', 'EX2300-24P')).toBe(false);
  });

  it('must be answered before the slip is sent', () => {
    const d = draft({ lines: { L20: tally({ count: '3' }) } });
    expect(buildSlip(d, [twenty], false).problems).toEqual(['Say which model is in the box for line 20.']);
  });

  it('records the line when the box holds what was ordered', () => {
    const d = draft({ lines: { L20: tally({ count: '1', box: 'EX2300-24P' }) } });
    expect(buildSlip(d, [twenty], false)).toMatchObject({ problems: [], units: [{ line: 'L20', serial: '' }], newLines: [] });
    expect(countLine(twenty, d.lines.L20!).owed).toBe(4);
  });

  it('records an item not on the order when the box holds the other, and the line stays owed', () => {
    const d = draft({ lines: { L20: tally({ count: '2', box: 'EX2300-48P', serials: 'DEMO-1' }) } });
    const built = buildSlip(d, [twenty], false);
    expect(built.newLines).toEqual([{ part: '', model: 'EX2300-48P', description: 'Switch EX2300-48P', note: '', number: '20', condition: 'refurbished' }]);
    expect(built.units).toEqual([{ newLine: 0, serial: 'DEMO-1' }, { newLine: 0, serial: '' }]);
    expect(countLine(twenty, d.lines.L20!).owed).toBe(5);
    expect(whatHappens(d, [twenty], 'PO-2041')).toContain('On line 20, what came is recorded as EX2300-48P, which is not on the order.');
  });
});

describe('the slip as sent', () => {
  it('needs a slip number or "not on the box", and something that came', () => {
    expect(buildSlip(draft({ number: ' - ' }), [ten], false).problems).toEqual(['Give the slip number, or tick "Not on the box".']);
    expect(buildSlip(draft(), [ten], false).problems).toEqual(['Say what came: give a count on at least one line.']);
    const d = draft({ number: 'typed then ticked', noNumber: true, lines: { L10: tally({ count: '1' }) } });
    const built = buildSlip(d, [ten], false);
    expect(built.problems).toEqual([]);
    expect(receiveBody(d, built, 4, { shown: [] }).number).toBe('');
  });

  it('asks about prices for a photo before it can be sent', () => {
    const d = draft({ lines: { L10: tally({ count: '1' }) }, photo: {} as File });
    expect(buildSlip(d, [ten], false).problems).toEqual(['Answer "Does it show prices?" for the photo.']);
    expect(buildSlip({ ...d, priced: false }, [ten], false).problems).toEqual([]);
  });

  it('adds an item that was not ordered, with its back-order count', () => {
    const extra = { ...newItem('1'), part: 'PSU-600-AC', count: '1', serials: 'DEMO-PSU-1', toCome: '2' };
    const d = draft({ items: [extra, newItem('2')], lines: { L10: tally({ toCome: '2' }) } });
    const built = buildSlip(d, [ten], false);
    expect(built.newLines).toEqual([{ part: 'PSU-600-AC', model: '', description: '', note: '', number: '', condition: '', backorder: 2 }]);
    expect(built.units).toEqual([{ newLine: 0, serial: 'DEMO-PSU-1' }]);
    expect(built.backorders).toEqual([{ line: 'L10', count: 2 }]);
  });

  it('starts a purchase from the items, with the supplier as typed and no line ids', () => {
    const d = draft({ supplierName: ' Example Supply ', items: [{ ...newItem('1'), description: 'Power supply', count: '1' }, { ...newItem('2'), part: 'SFP-10G-SR', count: '2' }] });
    const built = buildSlip(d, [], true);
    const body = startBody(d, built, { shown: [] });
    expect(body.supplierName).toBe('Example Supply');
    expect(body.units.map((u) => u.line)).toEqual([0, 1, 1]);
    expect(buildSlip({ ...d, supplierName: '' }, [], true).problems).toContain('Give the supplier’s name as it is on the slip.');
  });

  it('keeps one receive id however the form changes', () => {
    const a = draft({ lines: { L10: tally({ count: '1' }) } });
    const b = { ...a, lines: { L10: tally({ count: '2' }) } };
    const bodies = [a, b].map((d) => receiveBody(d, buildSlip(d, [ten], false), 1, { shown: [] }));
    expect(bodies[0]!.receiveId).toBe(bodies[1]!.receiveId);
  });

  it('says what stays owed and that what came waits on the purchase', () => {
    const d = draft({ lines: { L10: tally({ count: '4' }) } });
    expect(whatHappens(d, [ten], 'PO-2041')).toEqual(['4 items wait on PO-2041.', '2 stay owed.']);
  });
});

describe('a read from the scanner', () => {
  it('keeps a serial once and nothing that reads like a secret or a label', () => {
    expect(takeRead('DEMO-1', 'DEMO-1', [])).toEqual({ serial: 'DEMO-1' });
    expect(takeRead('demo-1', 'demo-1', ['DEMO-1'])).toEqual({ refused: 'demo-1 is already read.' });
    expect('refused' in takeRead('password hunter2hunter2', '<word> <word>', [])).toBe(true);
    expect('refused' in takeRead('https://a.example/scan#d/i', 'https://a.example/scan#d/i', [])).toBe(true);
    expect('refused' in takeRead('two words', 'two words', [])).toBe(true);
  });
});
