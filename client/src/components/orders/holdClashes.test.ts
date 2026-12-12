import { describe, expect, it } from 'vitest';

import type { OrderHold } from '../../api/orders';
import { heldShort, MEET_CHUNK, meetInChunks, sharedHolds, sharedRowWords, sharedWith } from './holdClashes';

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

describe('asking about a device with many ports', () => {
  const ports = Array.from({ length: 576 }, (_, i) => ({ design: 'D', device: 'big', port: `p${i}` }));

  it('asks in chunks the server takes and keeps every answer in its place', async () => {
    const sizes: number[] = [];
    const held = hold('O9', 1050, [], { device: 'big', port: 'p575' });
    const got = await meetInChunks(async (part) => {
      sizes.push(part.length);
      return { holds: [held], meets: part.map((a) => (a.port === 'p575' ? [0] : [])) };
    }, ports);
    expect(sizes).toEqual([MEET_CHUNK, 64]);
    expect(got).toHaveLength(576);
    expect(got[575].map((h) => h.order)).toEqual(['O9']);
    expect(got.slice(0, 575).every((m) => m.length === 0)).toBe(true);
  });

  it('fails the whole ask when any chunk fails, never answering "nothing held"', async () => {
    let n = 0;
    const ask = meetInChunks(async () => {
      n += 1;
      if (n === 2) throw new Error('refused');
      return { holds: [], meets: Array.from({ length: MEET_CHUNK }, () => []) };
    }, ports);
    await expect(ask).rejects.toThrow('refused');
  });
});
