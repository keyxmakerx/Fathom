// Placing received units (ADR-0111 decision 7), against a made-up closet and a made-up server:
// the claims, the one change, what the server leaves out of it, and what was already on order.

import { describe, expect, it } from 'vitest';

import type { Claim, ClaimFrom, NodeChoice } from '../../api/placing';
import { asString, fieldValue, findNode, readChassisFields, readDeviceFields, type Document } from '../../document/model';
import { notesOf } from '../../document/notes';
import { addStock, listStock, shipStock, stockItem } from '../../document/stock';
import { redo, undo } from '../../document/undo';
import { placedNodes } from '../purchases/putBack';
import { closet } from '../verify/fixture';
import type { RefusedReport } from '../design/liveSession';
import { assignOrdered, claimRanOut, ClaimHold, orderMatches, type Memory, type PlaceRow } from './placing';
import { sortInto, type Placing } from './sort';
import { isPlacingLabel, modelWords, planSort, placingLabel, type SortKind, type SortTargets } from './sortPlan';

const c = closet();
const ACTOR = '01ARZ3NDEKTSV4RRFFQ69G5FAV';
const LAPSED = 'the claim on it has run out; claim it again';
const targets: SortTargets = { device: { name: 'edge' }, spare: { model: '' }, part: { part: 'optic', model: '' }, storeId: c.store, bin: 'Shelf 2' };

const unit = (id: string, patch: Partial<PlaceRow> = {}): PlaceRow => ({ from: 'unit', id, serial: `DEMO-${id}`, model: 'SFP-DEMO-LR', part: 'PN-DEMO-1', condition: 'new', ...patch });

/** A server that makes ids, keeps what is claimed and released, and lets a claim run out. */
function server() {
  const log: string[] = [];
  let n = 0;
  let clock = 1_000_000;
  const memory = new Map<string, string>();
  const store: Memory = { getItem: (k) => memory.get(k) ?? null, setItem: (k, v) => void memory.set(k, v), removeItem: (k) => void memory.delete(k) };
  const calls = {
    claim: async (items: readonly (ClaimFrom & { kind: NodeChoice })[]): Promise<Claim[]> =>
      items.map((i) => {
        n += 1;
        const node = `${i.kind}:${`0`.repeat(22)}${String(n).padStart(4, '0')}`;
        log.push(`claim ${i.id} ${i.kind} ${n}`);
        return { from: i.from, id: i.id, node, until: clock + 15 * 60 };
      }),
    release: async (nodes: readonly string[]) => void log.push(`release ${nodes.map((x) => Number(x.slice(-4))).join(',')}`),
  };
  return {
    log,
    store,
    memory,
    calls,
    hold: (design = 'design-1') => new ClaimHold(design, calls, store, () => clock * 1000),
    wait: (seconds: number) => void (clock += seconds),
  };
}

const wanted = (kind: NodeChoice, ...ids: string[]) => ids.map((id) => ({ from: 'unit' as const, id, kind }));

describe('a claim', () => {
  it('is asked for once and kept, then asked for again with a new id when it has run out', async () => {
    const s = server();
    const hold = s.hold();
    const first = await hold.ensure(wanted('stock-item', 'a', 'b'));
    expect(await hold.ensure(wanted('stock-item', 'a', 'b'))).toEqual(first);
    expect(s.log).toEqual(['claim a stock-item 1', 'claim b stock-item 2']);
    // A minute from its end is as good as ended.
    s.wait(14 * 60);
    const second = await hold.ensure(wanted('stock-item', 'a', 'b'));
    expect(second.get('a')).not.toBe(first.get('a'));
    expect(s.log.slice(2)).toEqual(['release 1,2', 'claim a stock-item 3', 'claim b stock-item 4']);
  });

  it('is asked for again when a spare turns out to be a device, and only for that one', async () => {
    const s = server();
    const hold = s.hold();
    await hold.ensure(wanted('stock-item', 'a', 'b'));
    const now = await hold.ensure([...wanted('chassis', 'a'), ...wanted('stock-item', 'b')]);
    expect(now.get('a')!.startsWith('chassis:')).toBe(true);
    expect(s.log.slice(2)).toEqual(['release 1', 'claim a chassis 3']);
  });

  it('is let go when the panel closes, but not while a change using it is on its way', async () => {
    const s = server();
    const hold = s.hold();
    await hold.ensure(wanted('stock-item', 'a'));
    hold.sending = true;
    await hold.release();
    expect(s.log).toHaveLength(1);
    hold.sending = false;
    await hold.release();
    expect(s.log[1]).toBe('release 1');
    expect(s.memory.size).toBe(0);
  });

  it('left running by a page that was reloaded is let go before the units are claimed again', async () => {
    const s = server();
    await s.hold().ensure(wanted('stock-item', 'a'));
    const after = s.hold();
    await after.releaseLeftOver();
    await after.ensure(wanted('stock-item', 'a'));
    expect(s.log).toEqual(['claim a stock-item 1', 'release 1', 'claim a stock-item 2']);
  });

  it('tells the reasons a new claim answers from those it does not', () => {
    expect(claimRanOut(LAPSED)).toBe(true);
    expect(claimRanOut('it was placed or claimed once already and cannot be added again')).toBe(true);
    expect(claimRanOut('someone else has claimed it')).toBe(false);
    expect(claimRanOut('it can no longer be placed')).toBe(false);
  });
});

/** A design and a save that answers as told, once for each entry. */
function rig(answers: ((next: Document) => { refused?: string; report?: RefusedReport } | undefined)[] = [], doc: Document = c.doc) {
  const s = server();
  const hold = s.hold();
  let live = doc;
  const applied: Document[] = [];
  const marked: string[] = [];
  const deps = {
    store: {
      photo: async () => new Uint8Array(),
      sort: async (list: ReadonlyArray<{ id: string }>) => (marked.push(...list.map((x) => x.id)), []),
    },
    getDoc: () => live,
    premisesId: c.premises,
    actor: ACTOR,
    storeFile: async () => {
      throw new Error('no photo here');
    },
    apply: async (next: Document, onRefused?: (report: RefusedReport) => void) => {
      applied.push(next);
      const answer = answers[applied.length - 1]?.(next);
      if (answer?.report) onRefused?.(answer.report);
      if (answer?.refused !== undefined) return { refused: answer.refused };
      live = next;
    },
  };
  const placing = (rows: readonly PlaceRow[], kind: SortKind = 'spare', ordered: string | null = null): Placing => ({ hold, rows: rows.map((row) => ({ row, kind, serial: row.serial, ordered })) });
  return { s, hold, deps, placing, applied, marked, doc: () => live };
}

const newItems = (doc: Document, was: Document = c.doc) => {
  const had = new Set(listStock(was).map((i) => i.id));
  return listStock(doc).filter((i) => !had.has(i.id));
};
const added = (doc: Document) => doc.batches.at(-1)!.ops.flatMap((o) => (o.type === 'add_node' ? [o.node] : []));

describe('placing units into a design', () => {
  it('makes spares and a device with the server’s ids, in one change, with nothing of the purchase', async () => {
    const r = rig();
    const rows = [unit('u1'), unit('u2', { model: 'EX 2300 demo', part: '', condition: null }), unit('u3', { model: 'EX2300-24P', condition: 'used' })];
    const placing: Placing = { hold: r.hold, rows: rows.map((row, i) => ({ row, kind: i === 2 ? 'device' : 'spare', serial: row.serial, ordered: null })) };
    const out = await sortInto(r.deps, targets, [], placing);
    expect(out).toEqual({ ok: true, sorted: [], placed: ['u1', 'u2', 'u3'], leftOut: [] });
    expect(r.marked).toEqual([]);
    expect(r.applied).toHaveLength(1);
    const doc = r.doc();
    expect(doc.batches.length).toBe(c.doc.batches.length + 1);
    expect(isPlacingLabel(doc.batches.at(-1)!.label)).toBe(true);

    const bySerial = new Map(newItems(doc).map((i) => [i.serial, i]));
    const [one, two] = [bySerial.get('DEMO-u1'), bySerial.get('DEMO-u2')];
    expect([one!.id.slice(-4), two!.id.slice(-4)]).toEqual(['0001', '0002']);
    expect(one).toMatchObject({ model: 'SFP-DEMO-LR', serial: 'DEMO-u1', condition: 'new', storeId: c.store, bin: 'Shelf 2', state: 'spare', part: 'device', name: null });
    // Words that are no model go in the name.
    expect(two).toMatchObject({ model: null, name: 'EX 2300 demo', condition: null });
    // The device was claimed as a box, and its chassis has that id.
    const chassis = added(doc).find((id) => id.startsWith('chassis:'))!;
    expect(chassis.slice(-4)).toBe('0003');
    expect(readChassisFields(findNode(doc, chassis)!)).toMatchObject({ model: 'EX2300-24P', serial: 'DEMO-u3' });
    expect(asString(fieldValue(findNode(doc, chassis)!.fields, 'Chassis.condition'))).toBe('used');
    const device = added(doc).find((id) => id.startsWith('device:'))!;
    expect(readDeviceFields(findNode(doc, device)!).hostname).toBe('edge');
    expect(JSON.stringify(doc.batches.at(-1))).not.toContain('u1-purchase');
  });

  it('asks for the claim again when the save finds it has run out, and saves with the new ids', async () => {
    const r = rig([(next) => ({ refused: 'Nothing was changed.', report: { items: added(next).filter((id) => id.startsWith('stock-item:')).map((node) => ({ node, why: LAPSED })), leftOut: null } })]);
    const out = await sortInto(r.deps, targets, [], r.placing([unit('u1')]));
    expect(out).toMatchObject({ ok: true, placed: ['u1'] });
    expect(r.applied).toHaveLength(2);
    expect(added(r.applied[1]!)[0]).not.toBe(added(r.applied[0]!)[0]);
    expect(r.s.log).toEqual(['claim u1 stock-item 1', 'release 1', 'claim u1 stock-item 2']);
  });

  it('does not try a refusal a new claim cannot answer, and says nothing went in', async () => {
    const r = rig([(next) => ({ refused: 'Nothing was changed. Could not add it.', report: { items: added(next).map((node) => ({ node, why: 'you may no longer place it' })), leftOut: null } })]);
    const out = await sortInto(r.deps, targets, [], r.placing([unit('u1')]));
    expect(out).toEqual({ ok: false, message: 'The edit could not be saved, so nothing was put in. Nothing was changed. Could not add it.' });
    expect(r.applied).toHaveLength(1);
  });

  it('after a resend says which were left out, counts only the rest, and lets their claims go', async () => {
    const r = rig([
      (next) => {
        const bad = added(next).filter((id) => id.startsWith('stock-item:'))[1]!;
        return { report: { items: [{ node: bad, why: 'someone else has claimed it' }], leftOut: [bad] } };
      },
    ]);
    const out = await sortInto(r.deps, targets, [], r.placing([unit('u1'), unit('u2'), unit('u3')]));
    expect(out).toEqual({ ok: true, sorted: [], placed: ['u1', 'u3'], leftOut: [{ id: 'u2', why: 'someone else has claimed it' }] });
    expect(r.s.log.at(-1)).toBe('release 2');
  });

  it('puts an entry received on a phone and a unit from a purchase in one step, marking only the entry', async () => {
    const r = rig();
    const entry = { id: 'e1', addedBy: ACTOR, addedByName: 'Ann', createdAt: 1, place: null, countId: null, scannedByName: null, state: 'waiting' as const, became: null, decidedBy: null, decidedAt: null, version: 1, photos: 0, read: 'PHONE-1', note: '', order: null };
    const out = await sortInto(r.deps, { ...targets, spare: { model: 'TYPED-1' } }, [{ entry, kind: 'spare', serial: 'PHONE-1' }], r.placing([unit('u1')]));
    expect(out.ok).toBe(true);
    expect(r.marked).toEqual(['e1']);
    expect(r.doc().batches.length).toBe(c.doc.batches.length + 1);
    expect(newItems(r.doc()).map((i) => i.model).sort()).toEqual(['SFP-DEMO-LR', 'TYPED-1']);
  });
});

/** Two of a model on order, for a store and a bin, with a note; and one optic on its way with a serial. */
function withOrders(): { doc: Document; ordered: string; shipped: string } {
  const made = addStock(c.doc, [
    { part: 'optic', model: 'SFP-DEMO-LR', count: 3, state: 'on_order', storeId: c.store, bin: 'bin 9', note: 'for the new link', name: 'Long reach' },
    { part: 'optic', model: 'QSFP-DEMO', serial: 'SHIP-1', state: 'on_order' },
  ]);
  const [ordered, shipped] = made.ids as [string, string];
  return { doc: shipStock(made.doc, shipped, { carrier: 'Example Freight' }), ordered, shipped };
}

describe('something already on order', () => {
  const rows = (...u: PlaceRow[]) => u.map((r) => ({ id: r.id, model: r.model, part: r.part, serial: r.serial, device: false }));

  it('is found by model or part number or serial, and never assumed', () => {
    const { doc, ordered, shipped } = withOrders();
    const found = orderMatches(doc, rows(unit('u1', { model: 'sfp-demo-lr' }), unit('u2', { model: 'other', part: 'SFP-DEMO-LR' }), unit('u3', { model: 'x', part: '', serial: 'SHIP-1' }), unit('u4', { model: 'none', part: '' })));
    expect(found.map((m) => [m.item.id, m.rows])).toEqual([
      [ordered, ['u1', 'u2']],
      [shipped, ['u3']],
    ]);
    expect(assignOrdered(found, new Set())).toEqual(new Map());
    expect(assignOrdered(found, new Set([ordered]))).toEqual(
      new Map([
        ['u1', ordered],
        ['u2', ordered],
      ]),
    );
  });

  it('a device to place is only ever a drawn device', () => {
    const { doc } = withOrders();
    expect(orderMatches(doc, [{ id: 'u1', model: 'SFP-DEMO-LR', part: '', serial: '', device: true }])).toEqual([]);
  });

  it('ends in the same change, its place, name and note carried over, and one Undo reverses both', async () => {
    const { doc, ordered } = withOrders();
    const r = rig([], doc);
    const out = await sortInto(r.deps, targets, [], r.placing([unit('u1'), unit('u2')], 'spare', ordered));
    expect(out.ok).toBe(true);
    const after = r.doc();
    expect(after.batches.length).toBe(doc.batches.length + 1);
    // Three were on order, two arrived.
    expect(stockItem(after, ordered)).toMatchObject({ state: 'on_order', count: 1 });
    const placed = newItems(after, doc).sort((a, b) => a.serial!.localeCompare(b.serial!));
    expect(placed).toHaveLength(2);
    expect(placed[0]).toMatchObject({ part: 'optic', state: 'spare', storeId: c.store, bin: 'bin 9', note: 'for the new link', name: 'Long reach', serial: 'DEMO-u1' });

    const batch = after.batches.at(-1)!;
    const back = undo(after, batch.id, { actor: ACTOR, now: Date.now() });
    expect(stockItem(back, ordered)).toMatchObject({ state: 'on_order', count: 3 });
    expect(newItems(back, doc)).toEqual([]);
    // Redo brings both back, and either press is still known as a placing.
    const undone = back.batches.at(-1)!;
    const again = redo(back, undone.id, { actor: ACTOR, now: Date.now() });
    expect(newItems(again, doc)).toHaveLength(2);
    const nodes = placed.map((i) => i.id);
    for (const id of [batch.id, undone.id, again.batches.at(-1)!.id]) expect(placedNodes(again, id).sort()).toEqual(nodes);
  });

  it('ends a whole item whose one serial is the one that arrived, so that the serial is free', async () => {
    const { doc, shipped } = withOrders();
    const r = rig([], doc);
    const out = await sortInto(r.deps, targets, [], r.placing([unit('u3', { model: 'QSFP-DEMO', serial: 'SHIP-1' })], 'spare', shipped));
    expect(out.ok).toBe(true);
    expect(listStock(r.doc()).filter((i) => i.serial === 'SHIP-1').map((i) => [i.id === shipped, i.state])).toEqual([[false, 'spare']]);
  });

  it('a drawn device ends and its note goes onto the device placed', () => {
    const made = addStock(c.doc, { part: 'device', model: 'EX2300-24P', state: 'on_order', note: 'for the lobby' });
    const planned = planSort(
      made.doc,
      targets,
      [{ entryId: 'u1', kind: 'device', serial: 'DEMO-D1', note: '', photos: [], purchase: { node: `chassis:${'0'.repeat(26)}`, model: 'EX2300-24P', part: '', condition: null, ordered: made.ids[0]! } }],
      c.premises,
      { actor: ACTOR },
    );
    expect(stockItem(planned.doc, made.ids[0]!)).toBeNull();
    expect(notesOf(planned.doc, planned.became.get('u1')!).map((n) => n.text)).toEqual(['for the lobby']);
  });
});

describe('the words that go in', () => {
  it('takes a one-word model, else a one-word part number, else a name', () => {
    expect(modelWords({ model: 'EX2300-24P', part: 'PN 1' })).toEqual({ model: 'EX2300-24P' });
    expect(modelWords({ model: 'Patch panel', part: 'PN-24' })).toEqual({ model: 'PN-24' });
    expect(modelWords({ model: 'Patch panel', part: '' })).toEqual({ name: 'Patch panel' });
    expect(modelWords({ model: '', part: '' })).toEqual({});
  });

  it('knows a placing from any other change', () => {
    expect(isPlacingLabel(placingLabel(1))).toBe(true);
    expect(isPlacingLabel(placingLabel(12))).toBe(true);
    expect(isPlacingLabel('sort 2 from Unsorted')).toBe(false);
    expect(placedNodes(c.doc, c.doc.batches.at(-1)!.id)).toEqual([]);
  });
});
