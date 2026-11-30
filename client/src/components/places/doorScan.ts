// A room's door label (#378, ADR-0094 VER-0). The label's code is the ordinary scan link to the
// `Room` node in the building's floor plan design (`/scan#<plan design>/<room id>`), so it needs no
// new link form and nothing about the network rides in it. Scanning it opens what clicking the room
// on the building stop opens: the closet folder named as the room, at its latest design (App's
// `selectScope`). A room that names no closet, or a closet with no design yet, says so.

import { sortDesignsByRecency, type DesignSummary } from '../../api/designs';
import type { Scope } from '../../api/scopes';
import type { Document } from '../../document/model';
import { roomsOf } from '../../document/rooms';

/** How the building stop matches a room to a closet folder: the same words, any case. */
export const sameRoomName = (a: string, b: string): boolean => a.trim().toLowerCase() === b.trim().toLowerCase();

/** The closet folders of a building, as the building stop lists them. */
export function closetsOf(scopes: readonly Scope[], buildingScopeId: string): Scope[] {
  return scopes.filter((s) => s.parentScopeId === buildingScopeId && s.kind === 'rack');
}

export type DoorScan =
  | { kind: 'open'; room: string; closet: Scope; design: DesignSummary }
  | { kind: 'room-gone' }
  | { kind: 'no-closet'; room: string }
  | { kind: 'no-design'; room: string; closet: Scope };

/**
 * Where a scanned door label leads. `planDoc` is the floor plan design the label points into,
 * `planScopeId` its folder (the building); `scopes` and `designs` are what this account may read.
 */
export function doorScan(planDoc: Document, roomId: string, planScopeId: string, scopes: readonly Scope[], designs: readonly DesignSummary[]): DoorScan {
  const room = roomsOf(planDoc).find((r) => r.id === roomId);
  if (!room) return { kind: 'room-gone' };
  const closet = closetsOf(scopes, planScopeId).find((c) => sameRoomName(c.displayName, room.label));
  if (!closet) return { kind: 'no-closet', room: room.label };
  const design = sortDesignsByRecency(designs.filter((d) => d.scopeId === closet.scopeId))[0];
  if (!design) return { kind: 'no-design', room: room.label, closet };
  return { kind: 'open', room: room.label, closet, design };
}

/** What the person is told when a door label opens nothing. */
export function doorScanNotice(result: Exclude<DoorScan, { kind: 'open' }>): string {
  if (result.kind === 'room-gone') return 'That door label is for a room no longer on the floor plan.';
  if (result.kind === 'no-closet') return `The room ${result.room} has no closet folder of the same name, so there is nothing to open. A steward can make one.`;
  return `The closet ${result.closet.displayName} has no design yet, so there is nothing to open.`;
}
