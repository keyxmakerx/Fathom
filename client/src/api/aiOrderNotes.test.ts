import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('./signedFetch', () => ({ signedFetch: vi.fn() }));

import { dismissAiOrderNote, fetchAiOrderNotes } from './aiOrderNotes';
import { signedFetch } from './signedFetch';

const bytes = (v: unknown) => new TextEncoder().encode(JSON.stringify(v));

describe('an AI’s notes on an order job', () => {
  afterEach(() => vi.mocked(signedFetch).mockReset());

  it('reads the notes the server lists, and leaves out anything that is not one', async () => {
    vi.mocked(signedFetch).mockResolvedValue(
      bytes([
        { id: 'n1', job: 'check', text: 'Check the circuit id.', created: 1700000000, from: 'Claude' },
        { id: 'n2', job: 'check' },
        'nonsense',
      ]),
    );
    const notes = await fetchAiOrderNotes('org', 'order');
    expect(notes).toEqual([{ id: 'n1', job: 'check', text: 'Check the circuit id.', createdAt: 1700000000, from: 'Claude' }]);
    expect(vi.mocked(signedFetch).mock.calls[0].slice(0, 2)).toEqual(['GET', '/organisations/org/orders/order/ai-notes']);
  });

  it('is an empty list for an answer it cannot read', async () => {
    vi.mocked(signedFetch).mockResolvedValue(new TextEncoder().encode('not json'));
    expect(await fetchAiOrderNotes('org', 'order')).toEqual([]);
  });

  it('dismisses one by its id', async () => {
    vi.mocked(signedFetch).mockResolvedValue(bytes({ dismissed: true }));
    await dismissAiOrderNote('org', 'order', 'n1');
    expect(vi.mocked(signedFetch).mock.calls[0].slice(0, 2)).toEqual(['POST', '/organisations/org/orders/order/ai-notes/n1/dismiss']);
  });
});
