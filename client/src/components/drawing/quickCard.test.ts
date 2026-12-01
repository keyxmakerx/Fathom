import { describe, expect, it } from 'vitest';

import type { ChassisView, ClosetView } from './contract';
import { OPENS_HINT, quickCard, quickPortCard, roleWord } from './quickCard';

const port = (id: string, cabled: boolean) =>
  ({ id, label: id, connector: 'rj45', face: 'front', cable: cabled ? { cableId: 'k1', farPortId: 'p9', farChassisId: 'c2', outsideCloset: false } : null }) as unknown as ChassisView['ports'][number];

const chassis = (id: string, hostname: string, role: string | null, managementAddress: string | null, ports: ChassisView['ports']) =>
  ({ id, deviceId: `d-${id}`, hostname, model: '7050SX3', vendor: 'arista', positionU: 10, heightU: 1, face: 'front', ports, role, managementAddress, serial: null, psuInlets: [], singleFed: false, oneFitted: false, placement: 'rack', sketch: false }) as unknown as ChassisView;

const VIEW = {
  premisesId: 'p',
  racks: [
    {
      id: 'r1',
      label: 'Rack 1',
      heightU: 42,
      unitNumbering: 'ascending',
      chassis: [chassis('c1', 'sweetch', 'switch', ' 10.0.0.2 ', [port('p1', true), port('p2', false)]), chassis('c2', 'painite', 'access_point', null, [port('p9', true)])],
      shelves: [
        {
          id: 's1',
          label: 'Shelf',
          positionU: 6,
          heightU: 1,
          occupants: [{ id: 'c5', kind: 'chassis', label: 'nas-01', model: 'DS224+', slot: 1, ports: [port('p5', true), port('p6', false)], sketch: false, chassis: chassis('c5', 'nas-01', 'server', '10.0.0.5', [port('p5', true), port('p6', false)]) }],
        },
      ],
      freeRuns: [],
      row: null,
      bay: null,
    },
  ],
  cables: [{ id: 'k1', kind: 'patch', media: 'cat6', sheath: 'blue', label: null, lengthM: 3, ends: [{ portId: 'p1', chassisId: 'c1', rackId: 'r1' }, { portId: 'p9', chassisId: 'c2', rackId: 'r1' }] }],
  rows: [],
  surfaces: [
    {
      id: 'w1',
      label: 'Outside wall',
      form: 'wall',
      widthMm: null,
      heightMm: null,
      fixtures: [{ id: 'c7', kind: 'chassis', label: 'ap-01', model: 'G5', form: null, xMm: 0, yMm: 0, ports: [port('p7', false)], psuInlets: [], fixtures: [], chassis: chassis('c7', 'ap-01', 'access_point', '10.0.0.7', [port('p7', false)]) }],
    },
  ],
  unplaced: [],
  free: [{ id: 'f1', hostname: 'nas', role: null, model: '', x: 0, y: 0, portCount: 0 }],
  lines: [],
  labels: [],
} as unknown as ClosetView;

describe('quickCard', () => {
  it('gives a device its kind, name and address to copy, and keeps the address out of the rows', () => {
    const card = quickCard(VIEW, { kind: 'device', id: 'c1' })!;
    expect(card.kind).toBe('Switch');
    expect(card.title).toBe('sweetch');
    expect(card.address).toBe('10.0.0.2');
    expect(card.opens).toBe('inside');
    expect(card.rows.map((r) => r.key)).toEqual(['Model', 'Where', 'Ports']);
  });

  it('has no address to copy when none is set, and names a role in words', () => {
    const card = quickCard(VIEW, { kind: 'device', id: 'c2' })!;
    expect(card.address).toBeNull();
    expect(card.kind).toBe('Access point');
  });

  it('gives a device on a wall the same: its kind, its address to copy, and its ports', () => {
    const card = quickCard(VIEW, { kind: 'device', id: 'c7' })!;
    // A double-click opens a device on a wall as it does one in a rack, and the card says so.
    expect(card).toMatchObject({ kind: 'Access point', title: 'ap-01', address: '10.0.0.7', opens: 'inside' });
    expect(card.rows.map((r) => [r.key, r.value])).toEqual([
      ['Model', 'arista 7050SX3'],
      ['Where', 'Outside wall'],
      ['Ports', '0 of 1 cabled'],
    ]);
  });

  it('gives a device on a shelf the same, and says where its shelf is', () => {
    const card = quickCard(VIEW, { kind: 'device', id: 'c5' })!;
    expect(card).toMatchObject({ kind: 'Server', title: 'nas-01', address: '10.0.0.5', opens: 'inside' });
    expect(card.rows.map((r) => [r.key, r.value])).toEqual([
      ['Model', 'DS224+'],
      ['Where', 'Rack 1 · Shelf'],
      ['Ports', '1 of 2 cabled'],
    ]);
  });

  it('says what a shelf is and what is on it, with nothing to copy, and that a double-click opens it', () => {
    const card = quickCard(VIEW, { kind: 'shelf', id: 's1' })!;
    expect(card).toMatchObject({ kind: 'Shelf', title: 'Shelf', address: null, opens: 'shelf' });
    expect(OPENS_HINT[card.opens!]).toBe('Double-click to open the shelf');
    expect(card.rows.map((r) => [r.key, r.value])).toEqual([
      ['Where', 'Rack 1 · U6'],
      ['On it', 'nas-01'],
    ]);
  });

  it('calls a free box with no role a device', () => {
    expect(quickCard(VIEW, { kind: 'device', id: 'f1' })!.kind).toBe('Device');
  });

  it('says what a rack or a cable is, with nothing to open or copy', () => {
    expect(quickCard(VIEW, { kind: 'rack', id: 'r1' })).toMatchObject({ kind: 'Rack', title: 'Rack 1', address: null, opens: null });
    expect(quickCard(VIEW, { kind: 'cable', id: 'k1' })).toMatchObject({ kind: 'Cable', address: null, opens: null });
  });

  it('is nothing for a thing that is gone', () => {
    expect(quickCard(VIEW, { kind: 'device', id: 'gone' })).toBeNull();
  });

  it('words a role', () => {
    expect(roleWord('access_point')).toBe('Access point');
    expect(roleWord(null)).toBe('Device');
    expect(roleWord('  ')).toBe('Device');
  });
});

describe('quickPortCard (r116: a click on a port has a card of its own)', () => {
  it('is the port peek\'s title and rows under the word Port, with no address to copy', () => {
    const card = quickPortCard(null, VIEW, 'p1')!;
    expect(card.kind).toBe('Port');
    expect(card.title).toBe('p1');
    expect(card.address).toBeNull();
    expect(card.opens).toBeNull();
    expect(card.rows.map((r) => r.key)).toEqual(['To', 'VLAN', 'Cable']);
    expect(card.rows.find((r) => r.key === 'To')!.value).toContain('painite');
  });
  it('says Not connected for a free port, and has none for a port that is not here', () => {
    expect(quickPortCard(null, VIEW, 'p2')!.rows.find((r) => r.key === 'To')!.empty).toBe(true);
    expect(quickPortCard(null, VIEW, 'nope')).toBeNull();
  });
});
