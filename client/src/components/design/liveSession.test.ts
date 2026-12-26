import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiRefusal } from '../../api/errors';
import { FRAME_AUTHOR, FRAME_CHANGE, FRAME_PRESENCE, FRAME_RELOAD, FRAME_RESYNC, type FeedEvents, type LiveFrame } from '../../api/live';
import { changeOf, writeChange, type Change } from '../../document/change';
import { createRack, placeChassis } from '../../document/commands';
import { setDeviceField, setRackField } from '../../document/edit';
import { PUT_BACK_LABEL, putMineBack } from '../../document/liveDoc';
import { foldFrom } from '../../document/freeform';
import { restoreTo } from '../../document/restore';
import { redo, undo } from '../../document/undo';
import { addStock, removeStock, setStockItem } from '../../document/stock';
import { edgesIn, emptyDocument, findNode, formatNodeId, type Document } from '../../document/model';
import { newUlid } from '../../document/ulid';
import type { PointerInfo } from '../collab/pointers';
import { LiveEditing, presenceViewOf, type FeedLike, type LiveDeps, type LiveView } from './liveSession';

const T0 = 1_700_000_000_000;
const ME = '01ARZ3NDEKTSV4RRFFQ69G5FAV';
const THEM = '01BX5ZZKBKACTAV9WEVGEMMVRY';

const MODEL = {
  vendor: 'juniper',
  model: 'EX4300-48P',
  rackUnits: 1,
  reviewedBy: 'reviewer',
  source: { cite: 'cite', readOn: '2026-09-14' },
  psuSlots: [],
  faceplates: [{ face: 'front' as const, portCount: 1, ports: [{ kind: 'RJ45', number: 0, uplink: false, row: 'single' as const, column: 0, groupGapBefore: false }] }],
};

function world(): { base: Document; deviceId: string } {
  const premisesId = formatNodeId('Premises', newUlid(T0));
  const empty: Document = { ...emptyDocument(), nodes: [{ id: premisesId, existence: newUlid(T0), fields: {} }] };
  const withRack = createRack(empty, premisesId, { label: 'R1', heightU: 42, unitNumbering: 'ascending', actor: THEM, now: T0 + 1 });
  const rackId = withRack.nodes.find((n) => n.id !== premisesId)!.id;
  const placed = placeChassis(withRack, rackId, MODEL, 4, 'front', { actor: THEM, now: T0 + 2 });
  const chassisId = edgesIn(placed, rackId, 'MountedIn')[0].from;
  return { base: placed, deviceId: edgesIn(placed, chassisId, 'HasChassis')[0].from };
}

interface Rig {
  live: LiveEditing;
  views: LiveView[];
  events: () => FeedEvents;
  posts: Array<{ batch: string; after: number }>;
  saves: Document[];
  viewPosts: Array<{ view: string; selected: string | null }>;
  pointerPosts: Array<{ x: number; y: number } | null>;
  pointersHeard: PointerInfo[][];
  feed: { restarts: number; stops: number };
  post: ReturnType<typeof vi.fn>;
  reopen: ReturnType<typeof vi.fn>;
}

function rig(base: Document, over: Partial<LiveDeps> = {}): Rig {
  let events!: FeedEvents;
  const views: LiveView[] = [];
  const posts: Rig['posts'] = [];
  const saves: Document[] = [];
  const viewPosts: Array<{ view: string; selected: string | null }> = [];
  const pointerPosts: Rig['pointerPosts'] = [];
  const pointersHeard: PointerInfo[][] = [];
  const feed = { restarts: 0, stops: 0 };
  const post = vi.fn(async (c: Change, after: number) => {
    posts.push({ batch: c.batch.id, after });
    return after + 1;
  });
  const reopen = vi.fn(async () => ({ doc: base, version: 10 }));
  const live = new LiveEditing(
    {
      me: ME,
      canDraw: true,
      reopen,
      post,
      postView: async (v) => void viewPosts.push(v),
      postPointer: async (p) => void pointerPosts.push(p),
      onPointers: (list) => void pointersHeard.push(list),
      makeFeed: (_since, e): FeedLike => {
        events = e;
        return { start() {}, stop: () => void feed.stops++, restart: () => (feed.restarts++, true) };
      },
      save: (d) => saves.push(d),
      onView: (v) => views.push(v),
      now: () => Date.now(),
      ...over,
    },
    base,
    10,
  );
  live.start();
  return { live, views, events: () => events, posts, saves, viewPosts, pointerPosts, pointersHeard, feed, post, reopen };
}

const last = (r: Rig) => r.views[r.views.length - 1];
const frame = (type: number, version: number, bytes: Uint8Array): LiveFrame => ({ type, version, bytes });

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(T0 + 10_000);
});
afterEach(() => vi.useRealTimers());

describe('sending', () => {
  it('shows an edit at once, sends it once the stream is up, in order, naming the confirmed version', async () => {
    const { base, deviceId } = world();
    const r = rig(base);
    const a = setDeviceField(base, deviceId, 'hostname', 'one', { actor: ME, now: Date.now() });
    r.live.edit(a);
    const b = setDeviceField(a, deviceId, 'hostname', 'two', { actor: ME, now: Date.now() + 1 });
    r.live.edit(b);
    expect(last(r).pendingCount).toBe(2);
    expect(last(r).doc).toBe(b);
    expect(r.posts).toEqual([]); // stream not up yet

    r.events().status('up');
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).mode).toBe('live');
    expect(r.posts).toEqual([
      { batch: a.batches[a.batches.length - 1].id, after: 10 },
      { batch: b.batches[b.batches.length - 1].id, after: 10 },
    ]);

    // Echoes come back through the stream and empty the queue.
    r.events().frame(frame(FRAME_CHANGE, 11, writeChange(changeOf(base, a))));
    r.events().frame(frame(FRAME_CHANGE, 12, writeChange(changeOf(a, b))));
    expect(last(r).pendingCount).toBe(0);
    expect(last(r).doc).toBe(b);
  });

  it('drops a refused change and shows the server’s own sentence', async () => {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    r.post.mockRejectedValueOnce(new ApiRefusal(422, 'that value is not allowed', null));
    r.live.edit(setDeviceField(base, deviceId, 'hostname', 'one', { actor: ME, now: Date.now() }));
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).pendingCount).toBe(0);
    expect(last(r).note).toBe('that value is not allowed');
    expect(findNode(last(r).doc, deviceId)!.fields['Device.hostname']).toBeUndefined();
  });

  it('keeps a change it could not deliver and sends it again', async () => {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    r.post.mockRejectedValueOnce(new TypeError('network'));
    r.live.edit(setDeviceField(base, deviceId, 'hostname', 'one', { actor: ME, now: Date.now() }));
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).pendingCount).toBe(1);
    await vi.advanceTimersByTimeAsync(1000);
    expect(r.post).toHaveBeenCalledTimes(2);
  });

  it('shows the reconnecting line while a change cannot be delivered, and clears it once it is', async () => {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    r.post.mockRejectedValueOnce(new TypeError('network'));
    r.live.edit(setDeviceField(base, deviceId, 'hostname', 'one', { actor: ME, now: Date.now() }));
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).connected).toBe(true);
    expect(last(r).reconnecting).toBe(true);
    await vi.advanceTimersByTimeAsync(1000);
    expect(r.post).toHaveBeenCalledTimes(2);
    expect(last(r).reconnecting).toBe(false);
  });

  it('says it is reconnecting while the stream is down, and keeps changes without sending them', async () => {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    r.events().status('down');
    expect(last(r).reconnecting).toBe(true);
    r.live.edit(setDeviceField(base, deviceId, 'hostname', 'one', { actor: ME, now: Date.now() }));
    await vi.advanceTimersByTimeAsync(0);
    expect(r.post).not.toHaveBeenCalled();
    expect(last(r).pendingCount).toBe(1);
    r.events().status('up');
    await vi.advanceTimersByTimeAsync(0);
    expect(r.post).toHaveBeenCalledTimes(1);
    expect(last(r).reconnecting).toBe(false);
  });

  it('after 20 s of failing says what it keeps running into, and forgets it once a frame gets through', async () => {
    const { base } = world();
    const r = rig(base);
    r.events().status('up');
    r.events().status('down', 'The server answered 429: too many live streams on this design for this account');
    expect(last(r).reconnecting).toBe(true);
    expect(last(r).stuck).toBeNull();
    await vi.advanceTimersByTimeAsync(15_000);
    // Opening and failing again does not restart the clock: no frame came through.
    r.events().status('up');
    r.events().status('down', 'The server answered 429: too many live streams on this design for this account');
    expect(last(r).stuck).toBeNull();
    await vi.advanceTimersByTimeAsync(6_000);
    r.events().status('down', 'The server answered 429: too many live streams on this design for this account');
    expect(last(r).stuck).toBe('The server answered 429: too many live streams on this design for this account');
    r.events().status('up');
    expect(last(r).stuck).toBeNull();
    r.events().frame(frame(FRAME_PRESENCE, 10, new TextEncoder().encode('{"self":null,"others":[]}')));
    r.events().status('down', 'The server could not be reached.');
    expect(last(r).stuck).toBeNull();
  });

  it('says why after a change has failed to send four times', async () => {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    r.post.mockRejectedValue(new ApiRefusal(500, 'internal error', null));
    r.live.edit(setDeviceField(base, deviceId, 'hostname', 'one', { actor: ME, now: Date.now() }));
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).reconnecting).toBe(true);
    expect(last(r).stuck).toBeNull();
    await vi.advanceTimersByTimeAsync(1000 + 2000 + 4000);
    expect(r.post).toHaveBeenCalledTimes(4);
    expect(last(r).stuck).toBe('Sending a change failed: the server answered 500: internal error');
  });

  it('a reader sends nothing', async () => {
    const { base, deviceId } = world();
    const r = rig(base, { canDraw: false });
    r.events().status('up');
    r.live.edit(setDeviceField(base, deviceId, 'hostname', 'one', { actor: ME, now: Date.now() }));
    await vi.advanceTimersByTimeAsync(0);
    expect(r.post).not.toHaveBeenCalled();
    expect(last(r).pendingCount).toBe(0);
  });
});

/** A change that adds two spares, and the ids. */
function twoSpares(base: Document) {
  const out = addStock(
    base,
    [
      { part: 'optic', model: 'SFP-10G-SR', serial: 'TEST-1' },
      { part: 'optic', model: 'SFP-10G-SR', serial: 'TEST-2' },
    ],
    { actor: ME, now: Date.now() },
  );
  return { doc: out.doc, good: out.ids[0]!, bad: out.ids[1]! };
}

const spentFor = (node: string) => new ApiRefusal(422, 'some items cannot be placed', null, [{ node, why: 'it was put back' }]);
const has = (doc: Document, id: string) => findNode(doc, id) !== undefined && findNode(doc, id)!.absentSince === undefined;
const sent = (r: Rig, n: number) => r.post.mock.calls[n]![0] as Change;
const nodesIn = (c: Change) => c.batch.ops.flatMap((o) => (o.type === 'add_node' || o.type === 'revive' ? [o.type === 'add_node' ? o.node : o.element] : []));

describe('a refusal that names items (ADR-0111 7.4)', () => {
  it('sends an arrival again without them, once, under the same batch, and says what was left out', async () => {
    const { base, deviceId } = world();
    const r = rig(base);
    const { doc, good, bad } = twoSpares(base);
    r.post.mockRejectedValueOnce(spentFor(bad));
    const done = r.live.confirm(doc);
    const named = setDeviceField(doc, deviceId, 'hostname', 'one', { actor: ME, now: Date.now() + 1 });
    r.live.edit(named);
    r.live.edit(setStockItem(named, bad, { bin: 'bin 1' }, { actor: ME, now: Date.now() + 2 }));
    r.events().status('up');
    await vi.advanceTimersByTimeAsync(0);
    // The change, the rest of it, then the later change that does not depend on what was left out.
    expect(r.post).toHaveBeenCalledTimes(3);
    expect(sent(r, 1).batch.id).toBe(sent(r, 0).batch.id);
    expect(nodesIn(sent(r, 1))).toEqual([good]);
    expect(has(last(r).doc, good)).toBe(true);
    expect(has(last(r).doc, bad)).toBe(false);
    expect(findNode(last(r).doc, deviceId)!.fields['Device.hostname']!.value).toBe('one');
    expect(last(r).note).toContain('Left out: SFP-10G-SR (serial TEST-2) (it was put back). The rest was sent again.');
    r.events().frame(frame(FRAME_CHANGE, 11, writeChange(sent(r, 1))));
    r.events().frame(frame(FRAME_CHANGE, 12, writeChange(sent(r, 2))));
    expect(last(r).pendingCount).toBe(0);
    await expect(done).resolves.toBeUndefined();
  });

  it('drops the change on a second refusal, and says so', async () => {
    const { base } = world();
    const r = rig(base);
    r.events().status('up');
    const { doc, good, bad } = twoSpares(base);
    r.post.mockRejectedValueOnce(spentFor(bad)).mockRejectedValueOnce(spentFor(good));
    const done = r.live.confirm(doc);
    await vi.advanceTimersByTimeAsync(0);
    expect(r.post).toHaveBeenCalledTimes(2);
    expect(last(r).pendingCount).toBe(0);
    expect(has(last(r).doc, good)).toBe(false);
    expect(last(r).note).toContain('refused again, so it was dropped');
    await expect(done).resolves.toEqual({ refused: last(r).note });
  });

  it('sends nothing of a change that also removes something, and resolves as refused', async () => {
    const { base } = world();
    const had = twoSpares(base);
    const r = rig(had.doc);
    r.events().status('up');
    const ended = removeStock(had.doc, had.good, { actor: ME, now: Date.now() + 1 });
    const placed = addStock(ended, { part: 'card', model: 'CARD-X', serial: 'TEST-3' }, { actor: ME, now: Date.now() + 2 });
    r.post.mockRejectedValueOnce(spentFor(placed.ids[0]!));
    const done = r.live.confirm(foldFrom(placed.doc, had.doc.batches.length));
    await vi.advanceTimersByTimeAsync(0);
    expect(r.post).toHaveBeenCalledTimes(1);
    expect(has(last(r).doc, had.good)).toBe(true);
    expect(has(last(r).doc, placed.ids[0]!)).toBe(false);
    expect(last(r).note).toBe(
      'Nothing was changed. Could not add CARD-X (serial TEST-3) (it was put back). The same change also removes or alters other things, so none of it was sent.',
    );
    await expect(done).resolves.toEqual({ refused: last(r).note });
  });

  it('tells whoever is waiting what was left out, before saying the change went in (ADR-0111 placing)', async () => {
    const { base } = world();
    const r = rig(base);
    r.events().status('up');
    const { doc, good, bad } = twoSpares(base);
    r.post.mockRejectedValueOnce(spentFor(bad));
    const told: unknown[] = [];
    const done = r.live.confirm(doc, (report) => told.push(report));
    await vi.advanceTimersByTimeAsync(0);
    r.events().frame(frame(FRAME_CHANGE, 11, writeChange(sent(r, 1))));
    await expect(done).resolves.toBeUndefined();
    expect(told).toEqual([{ items: [{ node: bad, why: 'it was put back' }], leftOut: [bad] }]);
    expect(has(last(r).doc, good)).toBe(true);
  });

  it('tells it of a change left out whole', async () => {
    const { base } = world();
    const r = rig(base);
    r.events().status('up');
    const { doc, good, bad } = twoSpares(base);
    r.post.mockRejectedValueOnce(spentFor(bad)).mockRejectedValueOnce(spentFor(good));
    const told: unknown[] = [];
    const done = r.live.confirm(doc, (report) => told.push(report));
    await vi.advanceTimersByTimeAsync(0);
    await expect(done).resolves.toEqual({ refused: last(r).note });
    expect(told.at(-1)).toEqual({ items: [{ node: good, why: 'it was put back' }], leftOut: null });
  });

  it('refuses Redo of a placing that was put back to waiting, and says why', async () => {
    const { base } = world();
    const had = twoSpares(base);
    const by = { actor: ME, now: Date.now() + 1 };
    const undone = undo(had.doc, had.doc.batches.at(-1)!.id, by);
    const r = rig(undone);
    r.events().status('up');
    const why = 'it was placed or claimed once already and cannot be added again';
    r.post.mockRejectedValueOnce(
      new ApiRefusal(422, 'some items cannot be placed', null, [
        { node: had.good, why },
        { node: had.bad, why },
      ]),
    );
    r.live.edit(redo(undone, undone.batches.at(-1)!.id, { actor: ME, now: Date.now() + 2 }));
    await vi.advanceTimersByTimeAsync(0);
    expect(r.post).toHaveBeenCalledTimes(1);
    expect(has(last(r).doc, had.good)).toBe(false);
    expect(has(last(r).doc, had.bad)).toBe(false);
    expect(last(r).note).toContain('Nothing was changed. Could not add');
    expect(last(r).note).toContain(why);
  });

  /** A past save with two spares, and the design now: both removed, the device renamed. */
  function restoring() {
    const { base, deviceId } = world();
    const past = twoSpares(base);
    let now = removeStock(past.doc, past.good, { actor: ME, now: Date.now() + 1 });
    now = removeStock(now, past.bad, { actor: ME, now: Date.now() + 2 });
    now = setDeviceField(now, deviceId, 'hostname', 'since', { actor: ME, now: Date.now() + 3 });
    const next = restoreTo(now, past.doc, 'Restored a save', { actor: ME, now: Date.now() + 4 });
    return { ...past, past: past.doc, now, next, deviceId };
  }

  it('asks before restoring the rest, and sends nothing until answered', async () => {
    const w = restoring();
    const r = rig(w.now);
    r.events().status('up');
    r.post.mockRejectedValueOnce(spentFor(w.bad));
    r.live.edit(w.next, true);
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).ask).toContain('Cannot come back: SFP-10G-SR (serial TEST-2) (it was put back). Restore the rest without it?');
    r.live.edit(setDeviceField(last(r).doc, w.deviceId, 'role', 'switch', { actor: ME, now: Date.now() + 9 }));
    await vi.advanceTimersByTimeAsync(5_000);
    expect(r.post).toHaveBeenCalledTimes(1);

    r.live.answerRestore(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).ask).toBeNull();
    expect(r.post).toHaveBeenCalledTimes(3);
    expect(sent(r, 1).batch.id).toBe(sent(r, 0).batch.id);
    expect(nodesIn(sent(r, 1))).toEqual([w.good]);
    expect(has(last(r).doc, w.good)).toBe(true);
    expect(has(last(r).doc, w.bad)).toBe(false);
  });

  it('restores nothing on Cancel, and keeps what came after', async () => {
    const w = restoring();
    const r = rig(w.now);
    r.events().status('up');
    r.post.mockRejectedValueOnce(spentFor(w.bad));
    r.live.edit(w.next, true);
    await vi.advanceTimersByTimeAsync(0);
    r.live.edit(setDeviceField(last(r).doc, w.deviceId, 'role', 'switch', { actor: ME, now: Date.now() + 9 }));
    r.live.answerRestore(false);
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).ask).toBeNull();
    expect(r.post).toHaveBeenCalledTimes(2);
    expect(nodesIn(sent(r, 1))).toEqual([]);
    expect(has(last(r).doc, w.good)).toBe(false);
    expect(findNode(last(r).doc, w.deviceId)!.fields['Device.hostname']!.value).toBe('since');
    expect(findNode(last(r).doc, w.deviceId)!.fields['Device.role']!.value).toBe('switch');
  });

  it('a change waiting while the design falls back to whole saves hears how that save went', async () => {
    const { base } = world();
    let done!: (error: unknown) => void;
    const r = rig(base, { save: (_doc, d) => (done = d!) });
    const { doc, good } = twoSpares(base);
    const outcome = r.live.confirm(doc);
    r.events().status('unavailable');
    expect(has(last(r).doc, good)).toBe(true);
    done(new ApiRefusal(422, 'Not saved.', null));
    await expect(outcome).resolves.toEqual({ refused: 'Not saved.' });
  });
});

describe('without a live feed', () => {
  it('falls back to whole-document saves, today’s behaviour, including edits made while connecting', () => {
    const { base, deviceId } = world();
    const r = rig(base);
    const a = setDeviceField(base, deviceId, 'hostname', 'one', { actor: ME, now: Date.now() });
    r.live.edit(a);
    r.events().status('unavailable');
    expect(last(r).mode).toBe('legacy');
    expect(r.saves).toEqual([a]);
    const b = setDeviceField(a, deviceId, 'hostname', 'two', { actor: ME, now: Date.now() + 1 });
    r.live.edit(b);
    expect(r.saves).toEqual([a, b]);
    expect(last(r).doc).toBe(b);
    expect(last(r).pendingCount).toBe(0);
    expect(r.post).not.toHaveBeenCalled();
  });
});

describe('what others do', () => {
  const person = (account: string, name: string, initials: string, selected?: string | null) => ({ account, name, initials, ...(selected !== undefined ? { selected } : {}) });
  const presenceFrame = (self: object | null, others: object[]) =>
    frame(FRAME_PRESENCE, 0, new TextEncoder().encode(JSON.stringify({ self, others })));

  /** I wrote the role and it is confirmed; Bob then writes over it. */
  function overwritten() {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    r.events().frame(presenceFrame(person(ME, 'Ann Lee', 'AL'), [person(THEM, 'Bob Roe', 'BR')]));
    const mine = setDeviceField(base, deviceId, 'role', 'router', { actor: ME, now: Date.now() });
    r.live.edit(mine);
    r.events().frame(frame(FRAME_CHANGE, 11, writeChange(changeOf(base, mine))));
    const theirs = setDeviceField(mine, deviceId, 'role', 'switch', { actor: THEM, now: Date.now() + 5 });
    r.events().frame(frame(FRAME_CHANGE, 12, writeChange(changeOf(mine, theirs))));
    return { r, base, deviceId, mine, theirs };
  }

  it('tells the person, by name, device and panel label, when another person’s change lands on a field they wrote', async () => {
    const { r, deviceId } = overwritten();
    expect(last(r).self).toEqual(person(ME, 'Ann Lee', 'AL'));
    expect(last(r).people).toEqual([person(THEM, 'Bob Roe', 'BR')]);
    expect(last(r).overwrite?.lines).toEqual(['Bob Roe changed the role on an unnamed device in R1 U4 just after you']);
    expect(last(r).overwrite?.items.map((i) => i.yours)).toEqual(["yours router → Bob's switch"]);
    expect(last(r).overwrite?.keep).toBe("Keep Bob's");
    expect(last(r).overwrite?.anchor).toBe('role');
    expect(last(r).overwrite?.element).toBe(deviceId);
    expect(last(r).overwrite?.items.map((i) => i.field)).toEqual(['role']);
    expect(last(r).overwrite?.parts).toEqual([{ head: 'Bob Roe changed the role', on: 'an unnamed device in R1 U4', tail: ' just after you' }]);
    expect(findNode(last(r).doc, deviceId)!.fields['Device.role'].value).toBe('switch');

    r.live.putBack(last(r).overwrite!.items[0].id);
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).overwrite).toBeNull();
    expect(findNode(last(r).doc, deviceId)!.fields['Device.role'].value).toBe('router');
    expect(last(r).pendingCount).toBe(1);
    expect(r.posts[r.posts.length - 1].after).toBe(12);
  });

  it('keeps several overwrites in one notice, each with its own line and Put mine back', async () => {
    const { r, base, deviceId, theirs } = overwritten();
    const hostMine = setDeviceField(theirs, deviceId, 'hostname', 'mine-name', { actor: ME, now: Date.now() + 10 });
    r.live.edit(hostMine);
    r.events().frame(frame(FRAME_CHANGE, 13, writeChange(changeOf(theirs, hostMine))));
    const hostTheirs = setDeviceField(hostMine, deviceId, 'hostname', 'their-name', { actor: THEM, now: Date.now() + 15 });
    r.events().frame(frame(FRAME_CHANGE, 14, writeChange(changeOf(hostMine, hostTheirs))));
    void base;
    const o = last(r).overwrite!;
    expect(o.lines).toHaveLength(2);
    expect(o.lines[0]).toContain('Bob Roe changed the role');
    expect(o.lines[1]).toBe('Bob Roe changed the name on their-name just after you');
    expect(o.items).toHaveLength(2);
    r.live.putBack(o.items[0].id);
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).overwrite?.items).toHaveLength(1);
  });

  it('says it was a put-back when the other person puts their value back', () => {
    const { r, base, deviceId, theirs } = overwritten();
    void base;
    // Bob's value stands; Ann puts hers back, which Bob sees as Ann's put-back.
    const back = putMineBack(theirs, last(r).overwrite ? { element: deviceId, key: 'Device.role', by: ME, mine: { presence: 'set', value: 'router' }, theirs: { presence: 'set', value: 'switch' }, on: 'x', putBack: false, at: 1 } : (undefined as never), { actor: ME, now: Date.now() + 20 })!;
    expect(back.batches[back.batches.length - 1].label).toBe(PUT_BACK_LABEL);
  });

  it('lets the notice go once the person has written that field again, and does not bring it back', async () => {
    const { r, deviceId, theirs } = overwritten();
    expect(last(r).overwrite).not.toBeNull();
    // Ann types a newer role over Bob's: "yours router" is no longer what Put mine back should offer.
    const again = setDeviceField(theirs, deviceId, 'role', 'firewall', { actor: ME, now: Date.now() + 20 });
    r.live.edit(again);
    expect(last(r).overwrite).toBeNull();
    expect(findNode(last(r).doc, deviceId)!.fields['Device.role'].value).toBe('firewall');
    // Her change comes back confirmed, and the notice stays away.
    r.events().frame(frame(FRAME_CHANGE, 13, writeChange(changeOf(theirs, again))));
    await vi.advanceTimersByTimeAsync(0);
    expect(last(r).overwrite).toBeNull();
  });

  it('lets the notice go when someone else writes that field again', () => {
    const { r, deviceId, theirs } = overwritten();
    const third = setDeviceField(theirs, deviceId, 'role', 'access_point', { actor: 'someone third', now: Date.now() + 20 });
    r.events().frame(frame(FRAME_CHANGE, 13, writeChange(changeOf(theirs, third))));
    expect(last(r).overwrite).toBeNull();
  });

  it('keeps the notice while only other fields are written', () => {
    const { r, deviceId, theirs } = overwritten();
    const other = setDeviceField(theirs, deviceId, 'hostname', 'core-sw-01', { actor: ME, now: Date.now() + 20 });
    r.live.edit(other);
    expect(last(r).overwrite?.items.map((i) => i.yours)).toEqual(["yours router → Bob's switch"]);
    // The device has a name now, and the notice was written before it had one: it still names the field.
    expect(last(r).overwrite?.items.map((i) => i.field)).toEqual(['role']);
  });

  it('keeping theirs just dismisses the notice', () => {
    const { r } = overwritten();
    expect(last(r).overwrite).not.toBeNull();
    r.live.dismissOverwrite();
    expect(last(r).overwrite).toBeNull();
    expect(last(r).pendingCount).toBe(0);
  });

  it('says once that a change merged with another person’s on the same thing, and lets it go after a while', async () => {
    const { base, rackId } = (() => {
      const w = world();
      const rackId = w.base.nodes.find((n) => n.id.startsWith('rack:'))!.id;
      return { base: w.base, rackId };
    })();
    const r = rig(base);
    r.events().status('up');
    r.events().frame(presenceFrame(null, [person(THEM, 'Bob Roe', 'BR')]));
    const mine = setRackField(base, rackId, 'row', 'Row A', { actor: ME, now: Date.now() });
    r.live.edit(mine);
    r.events().frame(frame(FRAME_CHANGE, 11, writeChange(changeOf(base, mine))));
    const theirs = setRackField(mine, rackId, 'bay', 2, { actor: THEM, now: Date.now() + 5 });
    r.events().frame(frame(FRAME_CHANGE, 12, writeChange(changeOf(mine, theirs))));
    expect(last(r).merged).toBe("Your row change merged; you changed different fields. Both are in history.");
    expect(last(r).overwrite).toBeNull();
    await vi.advanceTimersByTimeAsync(21_000);
    expect(last(r).merged).toBeNull();
  });

  it('learns an author’s name from an author frame sent before their first change', () => {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    const mine = setDeviceField(base, deviceId, 'role', 'router', { actor: ME, now: Date.now() });
    r.live.edit(mine);
    r.events().frame(frame(FRAME_CHANGE, 11, writeChange(changeOf(base, mine))));
    r.events().frame(frame(FRAME_AUTHOR, 11, new TextEncoder().encode(JSON.stringify(person(THEM, 'Cy Dunn', 'CD')))));
    const theirs = setDeviceField(mine, deviceId, 'role', 'switch', { actor: THEM, now: Date.now() + 5 });
    r.events().frame(frame(FRAME_CHANGE, 12, writeChange(changeOf(mine, theirs))));
    expect(last(r).overwrite?.keep).toBe("Keep Cy's");
  });

  it('asks the stream to start again from its last version when one is missed', () => {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    const theirs = setDeviceField(base, deviceId, 'hostname', 'theirs', { actor: THEM, now: Date.now() });
    r.events().frame(frame(FRAME_CHANGE, 13, writeChange(changeOf(base, theirs))));
    expect(r.feed.restarts).toBe(1);
    expect(last(r).doc).toBe(base);
  });

  it('on a resync frame takes the design as it is now and streams on from its version', async () => {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    const whole = setDeviceField(base, deviceId, 'role', 'switch', { actor: THEM, now: Date.now() });
    r.reopen.mockResolvedValue({ doc: whole, version: 30 });
    r.events().frame(frame(FRAME_RESYNC, 0, new Uint8Array(0)));
    await vi.advanceTimersByTimeAsync(0);
    expect(r.reopen).toHaveBeenCalledTimes(1);
    expect(findNode(last(r).doc, deviceId)!.fields['Device.role'].value).toBe('switch');
    expect(r.feed.restarts).toBe(1);
  });

  it('stops listening when its own requests are refused for want of access', async () => {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    r.post.mockRejectedValueOnce(new ApiRefusal(403, 'no', null));
    r.live.edit(setDeviceField(base, deviceId, 'hostname', 'one', { actor: ME, now: Date.now() }));
    await vi.advanceTimersByTimeAsync(0);
    expect(r.feed.stops).toBe(1);
    expect(last(r).connected).toBe(false);
    expect(last(r).note).toContain('no longer have access');
    expect(r.post).toHaveBeenCalledTimes(1);
  });

  it('on a reload frame reopens the design and replays what is pending on top', async () => {
    const { base, deviceId } = world();
    const r = rig(base);
    r.events().status('up');
    r.post.mockImplementation(() => new Promise(() => {})); // never answers
    const mine = setDeviceField(base, deviceId, 'hostname', 'mine', { actor: ME, now: Date.now() });
    r.live.edit(mine);
    const whole = setDeviceField(base, deviceId, 'role', 'switch', { actor: THEM, now: Date.now() });
    r.reopen.mockResolvedValue({ doc: whole, version: 20 });
    r.events().frame(frame(FRAME_RELOAD, 20, new Uint8Array(0)));
    await vi.advanceTimersByTimeAsync(0);
    const fields = findNode(last(r).doc, deviceId)!.fields;
    expect(fields['Device.hostname'].value).toBe('mine');
    expect(fields['Device.role'].value).toBe('switch');
    expect(last(r).pendingCount).toBe(1);
  });
});

describe('presence', () => {
  it('the view is what is being looked at, never what is selected', () => {
    expect(presenceViewOf('racks')).toBe('canvas');
    expect(presenceViewOf('inventory')).toBe('inventory');
  });

  it('a tab in another view than the stream owner shows no dots, and shows them when it moves to the owner’s', () => {
    const { base } = world();
    const r = rig(base);
    r.events().status('up');
    r.live.setPresence('inventory', null);
    const bytes = new TextEncoder().encode(JSON.stringify({ self: null, others: [{ account: THEM, initials: 'SK', name: 'Sam Kerr', selected: null }] }));
    r.events().frame({ ...frame(FRAME_PRESENCE, 0, bytes), view: 'canvas' });
    expect(last(r).people).toEqual([]);
    r.live.setPresence('canvas', null);
    expect(last(r).people).toEqual([{ account: THEM, initials: 'SK', name: 'Sam Kerr', selected: null }]);
  });

  it('sends the view and selection when the stream is up and at most twice a second after that', async () => {
    const { base } = world();
    const r = rig(base);
    r.live.setPresence('canvas', null);
    await vi.advanceTimersByTimeAsync(1000);
    expect(r.viewPosts).toEqual([]); // not connected

    r.events().status('up');
    await vi.advanceTimersByTimeAsync(0);
    expect(r.viewPosts).toEqual([{ view: 'canvas', selected: null }]);
    r.live.setPresence('canvas', 'chassis:a');
    r.live.setPresence('canvas', 'chassis:b');
    r.live.setPresence('inventory', 'chassis:b');
    await vi.advanceTimersByTimeAsync(100);
    expect(r.viewPosts).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(500);
    expect(r.viewPosts).toEqual([
      { view: 'canvas', selected: null },
      { view: 'inventory', selected: 'chassis:b' },
    ]);
    // The same view and selection again sends nothing.
    r.live.setPresence('inventory', 'chassis:b');
    await vi.advanceTimersByTimeAsync(1000);
    expect(r.viewPosts).toHaveLength(2);
  });

  describe('pointers', () => {
    const them = (pointer?: { x: number; y: number }) => ({ account: THEM, initials: 'SK', name: 'Sam Kerr', selected: null, ...(pointer ? { pointer } : {}) });
    const presence = (others: object[]) => frame(FRAME_PRESENCE, 0, new TextEncoder().encode(JSON.stringify({ self: null, others })));

    function ready() {
      const { base } = world();
      const r = rig(base);
      r.live.setPresence('canvas', null);
      r.events().status('up');
      return r;
    }

    it('sends nothing while alone, and not off the canvas, then sends once someone else is here', async () => {
      const r = ready();
      r.live.setPointer({ x: 1, y: 2 });
      expect(r.pointerPosts).toEqual([]);
      r.events().frame({ ...presence([them()]), view: 'canvas' });
      r.live.setPointer({ x: 3, y: 4 });
      expect(r.pointerPosts).toEqual([{ x: 3, y: 4 }]);
      r.live.setPresence('inventory', null);
      await vi.advanceTimersByTimeAsync(1000);
      r.live.setPointer({ x: 5, y: 6 });
      expect(r.pointerPosts).toHaveLength(1);
    });

    it('holds moves to eight a second and says when the pointer leaves', async () => {
      const r = ready();
      r.events().frame({ ...presence([them()]), view: 'canvas' });
      for (let i = 0; i < 100; i += 1) {
        r.live.setPointer({ x: i, y: 0 });
        await vi.advanceTimersByTimeAsync(10);
      }
      expect(r.pointerPosts.length).toBeLessThanOrEqual(9);
      r.live.setPointer(null);
      expect(r.pointerPosts[r.pointerPosts.length - 1]).toBeNull();
    });

    it('has one pointer post in flight at a time, and what came meanwhile is the latest only, a clear last', async () => {
      const { base } = world();
      const released: Array<() => void> = [];
      const posted: Array<{ x: number; y: number } | null> = [];
      const r = rig(base, {
        postPointer: (p) => {
          posted.push(p);
          return new Promise<void>((resolve) => released.push(resolve));
        },
      });
      r.live.setPresence('canvas', null);
      r.events().status('up');
      r.events().frame({ ...presence([them()]), view: 'canvas' });
      r.live.setPointer({ x: 1, y: 1 });
      for (let i = 2; i < 6; i += 1) {
        await vi.advanceTimersByTimeAsync(130);
        r.live.setPointer({ x: i, y: i });
      }
      r.live.setPointer(null);
      expect(posted).toEqual([{ x: 1, y: 1 }]); // the rest wait for it to land
      released.shift()!();
      await vi.advanceTimersByTimeAsync(0);
      expect(posted).toEqual([{ x: 1, y: 1 }, null]); // the moves in between are dropped, the clear is not
    });

    it('waits longer between sends when the design is crowded', async () => {
      const r = ready();
      const crowd = Array.from({ length: 6 }, (_, i) => ({ account: `0${i}`, initials: 'XX', name: `Person ${i}`, selected: null }));
      r.events().frame({ ...presence(crowd), view: 'canvas' });
      r.live.setPointer({ x: 1, y: 1 });
      await vi.advanceTimersByTimeAsync(0);
      r.live.setPointer({ x: 2, y: 2 });
      await vi.advanceTimersByTimeAsync(130);
      expect(r.pointerPosts).toHaveLength(1);
      await vi.advanceTimersByTimeAsync(130);
      expect(r.pointerPosts).toEqual([{ x: 1, y: 1 }, { x: 2, y: 2 }]);
    });

    it('sends nothing before the stream is up', () => {
      const { base } = world();
      const r = rig(base);
      r.live.setPresence('canvas', null);
      r.live.setPointer({ x: 1, y: 1 });
      expect(r.pointerPosts).toEqual([]);
    });

    it('hands the pointers of others on, and a pointer that only moved does not re-render the page', () => {
      const r = ready();
      r.events().frame({ ...presence([them({ x: 1, y: 2 })]), view: 'canvas' });
      const renders = r.views.length;
      expect(r.pointersHeard[r.pointersHeard.length - 1]).toEqual([{ account: THEM, name: 'Sam Kerr', initials: 'SK', x: 1, y: 2 }]);
      r.events().frame({ ...presence([them({ x: 9, y: 9 })]), view: 'canvas' });
      expect(r.pointersHeard[r.pointersHeard.length - 1]).toEqual([{ account: THEM, name: 'Sam Kerr', initials: 'SK', x: 9, y: 9 }]);
      expect(r.views.length).toBe(renders);
      r.events().frame({ ...presence([them()]), view: 'canvas' });
      expect(r.pointersHeard[r.pointersHeard.length - 1]).toEqual([]);
      r.events().frame({ ...presence([{ ...them(), selected: 'chassis:a' }]), view: 'canvas' });
      expect(r.views.length).toBeGreaterThan(renders);
    });
  });
});
