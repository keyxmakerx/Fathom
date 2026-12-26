// The notice after undoing a placing (ADR-0111 decision 7.4): who is offered "Put back to
// waiting" (decision 2.1) and what one press sends.

import { beforeEach, describe, expect, it, vi } from 'vitest';

import { fetchCameFrom, fetchUnit, putUnitBack } from '../../api/placing';
import type { Level } from '../../api/purchases';
import { mayPutBack, putAllBack, UNDONE_REASON } from './putBack';

vi.mock('../../api/placing', async (original) => ({
  ...(await original<typeof import('../../api/placing')>()),
  fetchCameFrom: vi.fn(),
  fetchUnit: vi.fn(),
  putUnitBack: vi.fn(),
}));

const from = (unit: string) => ({ purchase: 'p1', slip: 's1', unit, supplier: 'Demo', poNumber: '', slipNumber: '', receivedByName: 'Ann', receivedAt: 1 });
const answer = (id: string, placedMine: boolean) => ({ id, state: 'placed' as const, claimed: false, design: 'd', node: null, checked: true, placedMine });

beforeEach(() => {
  vi.mocked(fetchCameFrom).mockReset().mockImplementation(async (_o, _d, node) => (node === 'stock-item:other' ? null : from(node)));
  vi.mocked(fetchUnit).mockReset().mockImplementation(async (_o, _p, unit) => answer(unit, unit === 'stock-item:mine'));
  vi.mocked(putUnitBack).mockReset();
});

const nodes = ['stock-item:mine', 'stock-item:theirs', 'stock-item:other'];
const offered = async (levels: Level[]) => (await mayPutBack('o', 'd', levels, nodes)).map((p) => p.unit);

describe('who is offered put back', () => {
  it('Edit for any unit a purchase placed, Receive only for their own, Read for none', async () => {
    expect(await offered(['edit'])).toEqual(['stock-item:mine', 'stock-item:theirs']);
    expect(await offered(['receive'])).toEqual(['stock-item:mine']);
    expect(await offered(['read'])).toEqual([]);
  });

  it('leaves out one that cannot be asked about', async () => {
    vi.mocked(fetchCameFrom).mockRejectedValueOnce(new Error('offline'));
    expect(await offered(['edit'])).toEqual(['stock-item:theirs']);
  });
});

describe('the one press', () => {
  it('sends each with its reason and keeps what was refused', async () => {
    vi.mocked(putUnitBack).mockResolvedValueOnce(answer('a', true)).mockRejectedValueOnce(new Error('It is still in the design.'));
    const units = [
      { purchase: 'p1', unit: 'a' },
      { purchase: 'p1', unit: 'b' },
    ];
    expect(await putAllBack('o', units)).toEqual({ done: [units[0]], refused: 'It is still in the design.' });
    expect(vi.mocked(putUnitBack).mock.calls).toEqual([
      ['o', 'p1', 'a', UNDONE_REASON],
      ['o', 'p1', 'b', UNDONE_REASON],
    ]);
  });
});
