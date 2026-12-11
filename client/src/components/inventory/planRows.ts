// The Maintenance kind's rows (#375): every plan in the design, with its state, window, progress, who it is
// assigned to and how many other plans meet it. Pure; reads `document/plans.ts` and `document/work.ts`.

import { couldTouch, isOver, listPlans, type Plan } from '../../document/plans';
import { readWork } from '../../document/work';
import type { Document } from '../../document/model';
import { windowText } from '../plans/plansModel';
import { stateWord } from '../work/workModel';
import { isoDayNumber } from './query';
import type { InvRow } from './kinds';
import { placeFacets } from './kinds';
import { uniquePlaces, type PlacesOf } from './thingPlaces';

export interface PlanRowContext {
  placesOf: PlacesOf;
  /** Who may be assigned work here, account id to name; null until the server has said. */
  people: Readonly<Record<string, string>> | null;
  /** Other plans that meet each plan on its devices, by plan id; null until the engine has counted. */
  clashes: ReadonlyMap<string, number> | null;
}

/** The day a window starts, from its `YYYY-MM-DD…` text; null when it has none. */
function windowDay(start: string): number | null {
  return isoDayNumber(start.slice(0, 10));
}

export function planRow(doc: Document, plan: Plan, ctx: PlanRowContext): InvRow {
  const done = plan.steps.filter((s) => s.state !== 'planned').length;
  const total = plan.steps.length;
  const assignedId = readWork(doc, plan.id)?.assignedTo ?? '';
  const assigned = assignedId === '' ? '' : ctx.people === null ? '' : (ctx.people[assignedId] ?? 'Someone without Draw here');
  // A finished plan meets nothing any more; the count is for plans still to run.
  const clashCount = isOver(plan) ? 0 : (ctx.clashes?.get(plan.id) ?? null);
  const targets = couldTouch(plan);
  const places = targets.length > 0 ? uniquePlaces(targets.flatMap((t) => ctx.placesOf(t))) : undefined;
  const day = windowDay(plan.windowStart);
  return {
    key: plan.id,
    selection: null,
    ownerId: null,
    cells: {
      title: plan.title,
      state: stateWord(plan.stage),
      window: windowText(plan.windowStart, plan.windowEnd),
      steps: total === 0 ? 'No steps' : `${done} of ${total}`,
      assigned,
      clashes: clashCount === null ? '' : clashCount === 0 ? 'None' : String(clashCount),
    },
    tags: [],
    ids: {},
    title: plan.title,
    sort: { window: day ?? Number.POSITIVE_INFINITY, steps: total === 0 ? -1 : done / total, ...(clashCount !== null ? { clashes: clashCount } : {}) },
    nums: { steps: done, total, ...(day !== null ? { window: day } : {}), ...(clashCount !== null ? { clashes: clashCount } : {}) },
    places,
    facets: {
      ...(places ? placeFacets(places) : {}),
      // `state:open` asks for every plan still to run, `state:over` for the rest; the word on screen works too.
      state: [stateWord(plan.stage), isOver(plan) ? 'over' : 'open'],
    },
  };
}

/** Every live plan, newest first, as `listPlans` gives them. */
export function maintenanceRows(doc: Document, ctx: PlanRowContext): InvRow[] {
  return listPlans(doc).map((p) => planRow(doc, p, ctx));
}

/** The plans whose clashes are worth counting: the ones still to run. */
export function plansToCount(doc: Document): string[] {
  return listPlans(doc)
    .filter((p) => !isOver(p))
    .map((p) => p.id);
}
