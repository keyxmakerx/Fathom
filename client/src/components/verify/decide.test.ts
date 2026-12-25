import { describe, expect, it } from 'vitest';

import type { CountView } from '../../api/counts';
import type { Document } from '../../document/model';
import { notesOf } from '../../document/notes';
import { missingSinceOf } from '../../document/stock';
import { undo } from '../../document/undo';
import { acceptCount } from './decide';
import { closet, DESIGN, ORIGIN } from './fixture';
import { elsewhereKey, missingKey } from './review';
import type { Refused } from './useCounts';
import { edgesIn } from '../../document/model';

const c = closet();
const T = Date.UTC(2026, 10, 30, 9, 0);
const finished = (over: Partial<CountView> = {}): CountView => ({
  id: 'k1',
  scope: c.racks.r1,
  scopeKind: 'rack',
  note: '',
  startedBy: 'acct-ann',
  startedByName: 'Ann',
  createdAt: T,
  state: 'finished',
  finishedAt: T,
  decidedBy: null,
  decidedAt: null,
  version: 2,
  scanCount: 2,
  scans: [
    { id: 's1', countId: 'k1', bucket: 'found', node: c.chassis.a, read: 'x', scannedBy: 'acct-ann', scannedByName: 'Ann', createdAt: T },
    { id: 's2', countId: 'k1', bucket: 'elsewhere', node: c.chassis.c, read: 'y', scannedBy: 'acct-ann', scannedByName: 'Ann', createdAt: T },
  ],
  ...over,
});
const deviceOf = (chassis: string) => edgesIn(c.doc, chassis, 'HasChassis')[0]!.from;
const picks = { ticked: new Set([elsewhereKey(c.chassis.c), missingKey(c.chassis.b)]) };

function rig(opts: { fresh?: CountView | Refused; apply?: { refused: string } | void; decide?: CountView | Refused } = {}) {
  const calls: string[] = [];
  let live: Document = c.doc;
  const deps = {
    store: {
      get: async () => opts.fresh ?? finished(),
      decide: async (_: unknown, verb: 'accept' | 'dismiss') => {
        calls.push(`decide:${verb}`);
        return opts.decide ?? finished({ state: 'accepted', version: 3 });
      },
    },
    getDoc: () => live,
    ctx: { origin: ORIGIN, designId: DESIGN },
    actor: 'acct-draw',
    apply: async (next: Document) => {
      calls.push('apply');
      if (opts.apply === undefined || !('refused' in opts.apply)) live = next;
      return opts.apply;
    },
  };
  return { deps, calls, doc: () => live };
}

describe('accepting a count at the desk', () => {
  it('writes the note and the mark as one undo step, saves, then marks the count accepted, in that order', async () => {
    const r = rig();
    const out = await acceptCount(r.deps, finished(), picks);
    expect(out).toMatchObject({ ok: true, wrote: 1 });
    expect(r.calls).toEqual(['apply', 'decide:accept']);
    const after = r.doc();
    expect(after.batches.length).toBe(c.doc.batches.length + 1);
    expect(after.batches[after.batches.length - 1]!.label).toBe('accepted the count of R1');
    expect(notesOf(after, deviceOf(c.chassis.c))).toHaveLength(1);
    expect(missingSinceOf(after, c.chassis.b)).not.toBeNull();
    const back = undo(after, after.batches[after.batches.length - 1]!.id, { actor: 'acct-draw', now: Date.now() });
    expect(notesOf(back, deviceOf(c.chassis.c))).toEqual([]);
    expect(missingSinceOf(back, c.chassis.b)).toBeNull();
  });

  it('a count with nothing to write is just marked accepted: no edit, no undo step', async () => {
    const r = rig();
    const out = await acceptCount(r.deps, finished(), { ticked: new Set() });
    expect(out).toMatchObject({ ok: true, wrote: 0 });
    expect(r.calls).toEqual(['decide:accept']);
  });

  it('if the edit cannot be saved the count is NOT marked accepted', async () => {
    const r = rig({ apply: { refused: 'That edit no longer fits.' } });
    const out = await acceptCount(r.deps, finished(), picks);
    expect(out).toMatchObject({ ok: false, reload: false });
    expect(out.ok === false && out.message).toMatch(/could not be saved, so the count is still waiting/);
    expect(r.calls).toEqual(['apply']);
  });

  it('a count someone else decided first is not applied a second time, and says so', async () => {
    const r = rig({ fresh: finished({ state: 'accepted', version: 3 }) });
    const out = await acceptCount(r.deps, finished(), picks);
    expect(out).toMatchObject({ ok: false, reload: true });
    expect(r.calls).toEqual([]);
  });

  it('a conflict when marking it accepted says the notes were added, and asks for a reload', async () => {
    const r = rig({ decide: { refused: 'Someone else changed this count first.', conflict: true } });
    const out = await acceptCount(r.deps, finished(), picks);
    expect(out).toMatchObject({ ok: false, reload: true });
    expect(out.ok === false && out.message).toMatch(/changes were made, but someone else decided/);
  });

  it('a read-only refusal reading the count stops before any edit', async () => {
    const r = rig({ fresh: { refused: 'You do not have permission to do that here.' } });
    const out = await acceptCount(r.deps, finished(), picks);
    expect(out).toMatchObject({ ok: false });
    expect(r.calls).toEqual([]);
  });
});
