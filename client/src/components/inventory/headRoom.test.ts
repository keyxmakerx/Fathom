import { describe, expect, it } from 'vitest';

import type { FieldDefView } from '../../api/fieldDefinitions';
import { readFileSync } from 'node:fs';

import { HEAD_EM, HEAD_ROOM_MAX, HEAD_TRACK_EM, headRoom, headTextWidth } from './headRoom';
import { allColumns, KINDS } from './kinds';

// What Chromium measured for each built-in head in the running app, in Liberation Sans, at the 11px floor of UI audit 7 (2026-12-18); the heads were measured at 10px on 2026-11-20 and 2026-12-11.
const MEASURED: ReadonlyArray<readonly [string, number]> = [
  ['Name', 36.19], ['Model', 44.63], ['Role', 34.36], ['Mgmt address', 102.23], ['In Termix', 65.33], ['Serial', 45.73],
  ['Running', 59.05], ['Firmware', 68.28], ['Where', 46.45], ['Ports', 43.2], ['Power', 47.06], ['Inlets', 45.13],
  ['Cables', 50.02], ['Last change', 89.53], ['Last verified', 95.41], ['Height (U)', 70.69], ['Row', 30.19], ['Bay', 24.5], ['Used', 34.97],
  ['Devices', 56], ['Free', 33.75], ['Label', 39.75], ['Kind', 30.69], ['Media', 40.34], ['Sheath', 50.41],
  ['Length (m)', 75.17], ['Ownership', 77.75], ['End A', 38.52], ['End B', 39.13], ['Port', 34.77], ['Device', 47.56],
  ['Connector', 80.59], ['Service', 55.8], ['Face', 33.14], ['Uplink', 46.34], ['Cable to', 62.81], ['MAC', 27.75],
  ['Part', 32.73], ['In', 13.2], ['Model or part no.', 130.77], ['Platform', 67.89], ['Chosen version', 115.03],
  ['Behind', 48.17], ['Held', 33.75], ['Prefix', 46.34], ['VLAN', 33.14], ['Site', 28.86], ['Gateway', 60.67],
  ['Prefixes', 63.22], ['Members', 63.33], ['Address', 60.89], ['Interface', 71.64], ['Subnet', 51.22], ['Tags', 33.55],
  // #375's Docs and Maintenance heads, measured the same way on 2026-12-11.
  ['Doc', 27.75], ['About', 43.41], ['On', 18.7], ['Files', 36.08], ['Links', 37.3], ['Last changed', 98.58], ['Plan', 33.14],
  ['State', 39.33], ['Window', 54.88], ['Steps done', 81.91], ['Assigned to', 86.89], ['Clashes', 59.06],
  // #59's Docs head, measured the same way on 2026-12-11 (Links measured 33.91 alongside it, as above).
  ['Links to', 58.53],
  // ADR-0110's Condition head, measured the same way on 2026-12-25 (Serial and Model measured as above alongside it).
  ['Condition', 71.63],
];

describe('the head size the room is worked out for', () => {
  // design/tokens.css is where --t-micro and --track-label are set; the table above is only right for them.
  const tokens = readFileSync(decodeURIComponent(new URL('../../../../design/tokens.css', import.meta.url).pathname), 'utf8');
  it('is --t-micro and --track-label from the design tokens', () => {
    const micro = /--t-micro:\s*([\d.]+)rem/.exec(tokens);
    const track = /--track-label:\s*([\d.]+)em/.exec(tokens);
    expect(micro, 'no --t-micro in design/tokens.css').not.toBeNull();
    expect(track, 'no --track-label in design/tokens.css').not.toBeNull();
    expect(Number(micro?.[1]) * 16).toBe(HEAD_EM);
    expect(Number(track?.[1])).toBe(HEAD_TRACK_EM);
  });
});

describe('headTextWidth', () => {
  // The browser kerns a few pairs closer, so the sum of the advances is the measured width or a little over.
  it('is what a browser measures, or up to 2.2px more, for every built-in head', () => {
    for (const [label, measured] of MEASURED) {
      const d = headTextWidth(label) - measured;
      expect(d, label).toBeGreaterThan(-0.05);
      expect(d, label).toBeLessThan(2.2);
    }
  });

  it('has a measurement for every built-in head', () => {
    const known = new Set(MEASURED.map(([label]) => label));
    for (const { key } of KINDS) for (const col of allColumns(key, [])) expect(known.has(col.label), `${key} › ${col.label}`).toBe(true);
  });

  it('measures the capitals, whatever case the label is written in', () => {
    expect(headTextWidth('mgmt address')).toBe(headTextWidth('MGMT ADDRESS'));
  });

  it('gives an accented capital its letter\'s width, and an unknown character a full em', () => {
    expect(headTextWidth('É')).toBe(headTextWidth('E'));
    expect(headTextWidth('場所')).toBeCloseTo(24.2, 5);
    expect(headTextWidth('')).toBe(0);
  });
});

describe('headRoom', () => {
  it('is the text, a little over, and what stands beside it', () => {
    expect(headRoom('Height (U)')).toBe(128);
    expect(headRoom('In')).toBe(68);
  });

  it('stops growing for a very long name', () => {
    expect(headRoom('Date the extended warranty on this device runs out')).toBe(HEAD_ROOM_MAX);
  });
});

describe('every column has room for its head', () => {
  it('the built-in columns of every kind', () => {
    for (const { key } of KINDS) {
      for (const col of allColumns(key, [])) expect(col.width, `${key} › ${col.label}`).toBeGreaterThanOrEqual(headRoom(col.label));
    }
  });

  it('keeps a column that was already wide enough as it was', () => {
    const byKey = new Map(allColumns('devices', []).map((c) => [c.key, c.width]));
    expect(byKey.get('name')).toBe(150);
    expect(byKey.get('where')).toBe(150);
    expect(byKey.get('tags')).toBe(160);
  });

  it('a custom field with a long name', () => {
    const def = (id: string, name: string, type: FieldDefView['type']): FieldDefView => ({ id, appliesTo: 'device', name, type, choices: [], version: 1, createdBy: 'a', archived: false });
    const cols = allColumns('devices', [def('f1', 'Warranty ends', 'date'), def('f2', 'Owner', 'text'), def('f3', 'Next maintenance window', 'text')]);
    const width = (name: string) => cols.find((c) => c.label === name)!.width;
    expect(width('Warranty ends')).toBe(headRoom('Warranty ends'));
    expect(width('Warranty ends')).toBeGreaterThan(100);
    expect(width('Owner')).toBe(140);
    expect(width('Next maintenance window')).toBe(headRoom('Next maintenance window'));
  });
});
