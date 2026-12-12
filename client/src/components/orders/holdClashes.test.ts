import { describe, expect, it } from 'vitest';

import type { OrderHold } from '../../api/orders';
import { heldShort, sharedHolds, sharedRowWords, sharedWith } from './holdClashes';

const hold = (order: string, number: number, meets: number[], over: Partial<OrderHold> = {}): OrderHold => ({
  order,
  number,
  code: 'DIA',
  name: 'Dedicated Internet Access',
  job: 'port',
  jobName: 'Pick the edge port',
  team: 'T-net',
  field: 'edge_port',
  design: 'D',
  device: 'pe1',
  port: 'Et49',
  meets,
  ...over,
});

describe('two open orders holding the same thing', () => {
  // The server's answer: O1 and O2 share Et49; O3 holds the device whole, meeting both.
  const holds = [hold('O1', 1042, [1, 2]), hold('O2', 1043, [0, 2]), hold('O3', 1044, [0, 1], { port: null, field: 'edge_device' }), hold('O4', 1045, [], { port: 'Et50' })];

  it('reads which of an order’s holds meet another order’s, from the server’s places only', () => {
    expect(sharedHolds(holds, 'O1').map((x) => x.others.map((o) => o.order))).toEqual([['O2', 'O3']]);
    expect(sharedHolds(holds, 'O4')).toEqual([]);
    expect(sharedWith(holds, 'O2').others.map((o) => o.number)).toEqual([1042, 1044]);
  });

  it('says it on the row and in a picker', () => {
    expect(sharedRowWords(sharedWith(holds, 'O1'))).toBe('Holds the same device as W-1043 · DIA and W-1044 · DIA');
    expect(sharedRowWords(sharedWith(holds.slice(0, 2).map((h) => ({ ...h, meets: h.meets.filter((i) => i < 2) })), 'O1'))).toBe('Holds the same port as W-1043 · DIA');
    expect(sharedRowWords({ others: [], ports: true })).toBeNull();
    expect(heldShort([holds[0], holds[0]])).toBe(' · held by W-1042 · DIA');
    expect(heldShort(undefined)).toBe('');
  });
});
