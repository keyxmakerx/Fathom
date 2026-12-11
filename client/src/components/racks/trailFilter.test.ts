import { describe, expect, it } from 'vitest';

import { createRack } from '../../document/commands';
import { setRackField } from '../../document/edit';
import { emptyDocument, formatNodeId, type Batch, type Document } from '../../document/model';
import type { Plan, PlanStep } from '../../document/plans';
import { newUlid } from '../../document/ulid';
import { putBack, undo, UndoConflictError } from '../../document/undo';
import { anchorOf, filterBatches, filterChoices, kindsOf, liveStepAt, NO_FILTER, planGroups, planWindow, trailShow } from './trailFilter';

const NOW = Date.UTC(2026, 11, 11, 15, 0, 0);
const SAM = '01ARZ3NDEKTSV4RRFFQ69G5FAV';
const KEY = '01ARZ3NDEKTSV4RRFFQ69G5FBV';

function base(): { doc: Document; premises: string } {
  const premises = formatNodeId('Premises', newUlid(NOW - 10 * 86_400_000));
  return { doc: { ...emptyDocument(), nodes: [{ id: premises, existence: newUlid(NOW - 10 * 86_400_000), fields: {} }] }, premises };
}

/** Two racks: R1 by Sam ten days ago, R2 by Key today, and Sam renaming R2's row an hour later. */
function trail(): { doc: Document; r1: string; r2: string } {
  const { doc: d0, premises } = base();
  const d1 = createRack(d0, premises, { label: 'R1', heightU: 42, unitNumbering: 'ascending', actor: SAM, now: NOW - 10 * 86_400_000 });
  const r1 = d1.nodes.find((n) => n.id.startsWith('rack'))!.id;
  const d2 = createRack(d1, premises, { label: 'R2', heightU: 42, unitNumbering: 'ascending', actor: KEY, now: NOW - 2 * 3_600_000 });
  const r2 = d2.nodes.find((n) => n.id.startsWith('rack') && n.id !== r1)!.id;
  const d3 = setRackField(d2, r2, 'row', 'Row A', { actor: SAM, now: NOW - 3_600_000 });
  return { doc: d3, r1, r2 };
}

describe('the trail filters', () => {
  it('keep changes by one person, from today, on one rack', () => {
    const { doc, r1, r2 } = trail();
    expect(filterBatches(doc, { ...NO_FILTER, who: SAM }, NOW)).toHaveLength(2);
    expect(filterBatches(doc, { ...NO_FILTER, when: 'today' }, NOW)).toHaveLength(2);
    expect(filterBatches(doc, { ...NO_FILTER, when: 'week' }, NOW)).toHaveLength(2);
    expect(filterBatches(doc, { ...NO_FILTER, on: r1 }, NOW)).toHaveLength(1);
    expect(filterBatches(doc, { ...NO_FILTER, on: r2, who: SAM }, NOW)).toHaveLength(1);
    expect(filterBatches(doc, { ...NO_FILTER, what: 'cables' }, NOW)).toHaveLength(0);
    expect(filterBatches(doc, { ...NO_FILTER, what: 'devices' }, NOW)).toHaveLength(3);
  });

  it('read what a change touched and what it was on', () => {
    const { doc, r2 } = trail();
    expect([...kindsOf(doc, doc.batches[2]!)]).toEqual(['devices']);
    expect(anchorOf(doc, r2)).toBe(r2);
    const choices = filterChoices(doc);
    expect(choices.who.map((w) => w.value).sort()).toEqual([KEY, SAM].sort());
    expect(choices.on).toHaveLength(2);
  });

  it('show on canvas draws what still stands and counts what is gone', () => {
    const { doc } = trail();
    const live = trailShow(doc, doc.batches, () => 'Sam', () => '09:14');
    expect(live.items[0]!.word).toBe('ADDED · Sam 09:14');
    // R1 taken back by Sam: its change touched only what is gone now.
    const after = undo(doc, doc.batches[0]!.id, { actor: SAM, now: NOW });
    const show = trailShow(after, [doc.batches[0]!], () => 'Sam', () => '09:14');
    expect(show.items).toHaveLength(0);
    expect(show.gone).toBe(1);
  });
});

describe('the plan view', () => {
  const step = (label: string, doneAt: string): PlanStep => ({ id: `s${label}`, label, change: `step ${label}`, doneAt }) as PlanStep;
  const at = (ms: number): Batch => ({ id: newUlid(ms), label: 'x', ops: [] });
  const hour = (h: number) => Date.UTC(2026, 11, 11, h, 0, 0);

  it('places each change under the step live when it was made, and the rest outside any step', () => {
    const steps = [step('1', new Date(hour(9) + 20 * 60_000).toISOString()), step('2', new Date(hour(9) + 40 * 60_000).toISOString()), step('3', '')];
    expect(liveStepAt(steps, hour(9) + 10 * 60_000)?.label).toBe('1');
    expect(liveStepAt(steps, hour(9) + 30 * 60_000)?.label).toBe('2');
    expect(liveStepAt(steps, hour(9) + 50 * 60_000)?.label).toBe('3');
    const done = [step('1', new Date(hour(9) + 20 * 60_000).toISOString())];
    expect(liveStepAt(done, hour(9) + 30 * 60_000)).toBeNull();

    const plan = { windowStart: new Date(hour(9)).toISOString(), windowEnd: new Date(hour(10)).toISOString(), steps: done } as Plan;
    expect(planWindow(plan)).toEqual({ start: hour(9), end: hour(10) });
    const groups = planGroups(plan, [at(hour(9) + 5 * 60_000), at(hour(9) + 45 * 60_000)]);
    expect(groups.map((g) => [g.step, g.batches.length])).toEqual([
      ['1', 1],
      [null, 1],
    ]);
  });
});

describe('putting back a colleague’s change', () => {
  it('reverses it as a new change naming the batch, which Undo would refuse as not yours', () => {
    const { doc } = trail();
    const target = doc.batches[1]!; // Key's R2
    expect(() => undo(doc, target.id, { actor: SAM, now: NOW })).toThrow(UndoConflictError);
    // Sam's later row change on R2 depends on it, so even a Steward cannot put it back now.
    expect(() => putBack(doc, target.id, { actor: SAM, now: NOW })).toThrow(UndoConflictError);
    // Sam's own row change can be put back by Key, the Steward.
    const row = doc.batches[2]!;
    const back = putBack(doc, row.id, { actor: KEY, now: NOW });
    const last = back.batches[back.batches.length - 1]!;
    expect(last.reverses).toBe(row.id);
    expect(last.label.startsWith('put back of ')).toBe(true);
  });
});
