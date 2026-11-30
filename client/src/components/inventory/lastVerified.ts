// Last verified (ADR-0094 decision 7): when an accepted count last found or moved a thing, and who
// counted it. It comes from the server's count store, so it is laid over the rows here and never
// written to the design or kept in `schema/`. Pure.

import type { VerifiedView } from '../../api/counts';
import type { InvRow } from './kinds';
import { isoDayNumber, isoDayOf } from './query';

/** For each node (`<kind>:<ULID>`), the newest accepted count that found it. */
export type VerifiedMap = ReadonlyMap<string, VerifiedView>;

export const verifiedMap = (list: readonly VerifiedView[]): VerifiedMap => new Map(list.map((v) => [v.node, v] as const));

/** The word `verified:never` asks for, and the cell says. */
export const NEVER = 'never';

/** The kinds of row a count can see, and which of a row's nodes the count names: a device is counted by its chassis, a rack by its own label. */
const NODE_OF: Readonly<Record<string, (r: InvRow) => string | undefined>> = {
  devices: (r) => r.ids.chassisId,
  racks: (r) => r.ids.rackId,
};

/** "2026-11-30 · Ann", or "Never" for a thing no accepted count has seen. */
export function verifiedText(v: Pick<VerifiedView, 'at' | 'byName'> | undefined): string {
  return v ? `${isoDayOf(v.at)} · ${v.byName}` : 'Never';
}

/** One row with its Last verified cell, the words the filter line asks about, and a number to sort by. */
function overlay(row: InvRow, node: string | undefined, map: VerifiedMap): InvRow {
  const v = node ? map.get(node) : undefined;
  const day = v ? isoDayOf(v.at) : null;
  const n = day === null ? null : isoDayNumber(day);
  return {
    ...row,
    cells: { ...row.cells, verified: verifiedText(v) },
    facets: { ...row.facets, verified: [day ?? NEVER] },
    nums: n === null ? row.nums : { ...row.nums, verified: n },
    // Never sorts before every date, so the oldest-first order starts with what no count has seen.
    sort: { ...row.sort, verified: n ?? -1 },
  };
}

/**
 * The rows with Last verified laid over them, for the kinds a count can see. With no map (the counts
 * have not loaded, or the person may not read them) the rows are returned as they are, so a blank
 * cell is never read as "never".
 */
export function withVerified(rowsByKind: Readonly<Record<string, InvRow[]>>, map: VerifiedMap | null): Record<string, InvRow[]> {
  if (map === null) return rowsByKind as Record<string, InvRow[]>;
  const out: Record<string, InvRow[]> = { ...rowsByKind };
  for (const [kind, nodeOf] of Object.entries(NODE_OF)) {
    const rows = rowsByKind[kind];
    if (rows) out[kind] = rows.map((r) => overlay(r, nodeOf(r), map));
  }
  return out;
}
