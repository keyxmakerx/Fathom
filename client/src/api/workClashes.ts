// Work that clashes across designs (sign-off r105 part 2, ADR-0107): the server compares the open work in every
// design through the estate index (`crates/fathom-server/src/work_clashes.rs`). Inside one design the engine answers
// (`OP_WORK_CLASHES`); this reads the rest. Work in a design this person can't open comes as one `unseen` line that
// names only their own devices.

import { body } from './fieldDefinitions';
import { signedFetch } from './signedFetch';

export interface Named {
  id: string;
  name: string;
}

/** Open work in another design that meets this one. */
export interface ElsewhereClash {
  kind: 'plan' | 'issue';
  design: string;
  designName: string | null;
  element: string;
  number: number | null;
  title: string;
  /** 'planned' or 'doing' for a plan; the issue's stage for an issue. */
  stage: string;
  window: { start: string; end: string };
  assignedTo: string;
  team: string;
  author: string;
  /** This design's devices and ports it meets, by this design's own names. */
  devices: Named[];
  ports: Named[];
  /** The sites keep different time zones and the windows come within a day: they may overlap. */
  maybe: boolean;
}

/** Other work in designs this person can't open, on these devices of theirs, at the same time. */
export interface Unseen {
  devices: Named[];
  maybe: boolean;
}

export interface Clashes {
  clashes: ElsewhereClash[];
  unseen: Unseen | null;
}

export interface ClashesAnswer extends Clashes {
  /** Names of the accounts the clashing work is assigned to. */
  people: Record<string, string>;
  /** The design changed since the index last read it: ask again shortly. */
  behind: boolean;
}

export const NO_ELSEWHERE: ClashesAnswer = { clashes: [], unseen: null, people: {}, behind: false };

const str = (v: unknown): string => (typeof v === 'string' ? v : '');

function named(v: unknown): Named[] {
  if (!Array.isArray(v)) return [];
  return v.map((x) => {
    const o = (x ?? {}) as Record<string, unknown>;
    return { id: str(o.id), name: str(o.name) };
  });
}

/** The server's `clashes` list, as found on a Work tab row or in the clash route's answer. */
export function parseClashList(raw: unknown): Clashes {
  const clashes: ElsewhereClash[] = [];
  let unseen: Unseen | null = null;
  if (!Array.isArray(raw)) return { clashes, unseen };
  for (const item of raw) {
    const o = (item ?? {}) as Record<string, unknown>;
    if (o.kind === 'unseen') {
      unseen = { devices: named(o.devices), maybe: o.maybe === true };
      continue;
    }
    if (o.kind !== 'plan' && o.kind !== 'issue') continue;
    clashes.push({
      kind: o.kind,
      design: str(o.design),
      designName: typeof o.designName === 'string' ? o.designName : null,
      element: str(o.element),
      number: typeof o.number === 'number' ? o.number : null,
      title: str(o.title),
      stage: str(o.stage),
      window: { start: str(o.windowStart), end: str(o.windowEnd) },
      assignedTo: str(o.assignedTo),
      team: str(o.team),
      author: str(o.author),
      devices: named(o.devices),
      ports: named(o.ports),
      maybe: o.maybe === true,
    });
  }
  return { clashes, unseen };
}

export function parseClashes(bytes: Uint8Array): ClashesAnswer {
  const raw = JSON.parse(new TextDecoder().decode(bytes)) as { clashes?: unknown; people?: Record<string, unknown>; behind?: unknown };
  const people: Record<string, string> = {};
  for (const [k, v] of Object.entries(raw.people ?? {})) if (typeof v === 'string') people[k] = v;
  return { ...parseClashList(raw.clashes), people, behind: raw.behind === true };
}

const path = (organisationId: string) => `/organisations/${encodeURIComponent(organisationId)}/work/clashes`;

/** Open work in other designs on the devices a plan could touch, as of the plan's last index rebuild. */
export async function fetchPlanClashesElsewhere(organisationId: string, designId: string, planId: string): Promise<ClashesAnswer> {
  return parseClashes(await signedFetch('POST', path(organisationId), body({ design: designId, plan: planId })));
}

/** Open work in any design that meets things an order holds (ADR-0084 decision 18): [design, device, port or null]. */
export async function fetchHeldClashes(organisationId: string, things: ReadonlyArray<readonly [string, string, string | null]>): Promise<ClashesAnswer> {
  return parseClashes(await signedFetch('POST', path(organisationId), body({ things: things.map((t) => [...t]) })));
}

/** "W-41 Replace PSU" or the title alone before the work has a number. */
export function clashName(c: Pick<ElsewhereClash, 'number' | 'title'>): string {
  return c.number != null ? `W-${c.number} ${c.title}` : c.title;
}

/** The unseen line: "Other work you can't open is on edge-r1 then", or "may be on" when only the time zones say so. */
export function unseenWords(u: Unseen): string {
  const where = u.devices.map((d) => d.name).join(', ');
  return `Other work you can't open ${u.maybe ? 'may be' : 'is'} on ${where} then.`;
}
