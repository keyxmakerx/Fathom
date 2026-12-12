// What a folder's stops mean for one plan in the panel (ADR-0107 §2, §3).
import type { Freeze } from '../../api/planApprovals';
import { browserZone, freezeWords, inForce, windowInFreeze } from '../../api/planStops';
import { asString, fieldValue, parseNodeId, type Document } from '../../document/model';
import type { WorkClash } from './clashes';
import type { Unseen } from '../../api/workClashes';

/** The time zone this design's sites keep, when they name exactly one; else this browser's. */
export function siteZone(doc: Document | null): string {
  const zones = new Set<string>();
  for (const n of doc?.nodes ?? []) {
    if (n.absentSince !== undefined || parseNodeId(n.id).kind !== 'Site') continue;
    const z = asString(fieldValue(n.fields, 'Site.timezone'));
    if (z) zones.add(z);
  }
  return zones.size === 1 ? [...zones][0] : browserZone();
}

/** Clashes the hard stop counts: every one in this design, and elsewhere only those that surely overlap. */
export function sureClashes(clashes: readonly WorkClash[], unseen: Unseen | null): number {
  return clashes.filter((c) => !c.elsewhere?.maybe).length + (unseen && !unseen.maybe ? 1 : 0);
}

/** Why a planned plan can't start now because of its folder's stops, or null. */
export function stopWhy(stops: boolean, freezes: readonly Freeze[], sure: number, nowUnix: number): string | null {
  const now = freezes.find((f) => inForce(f, nowUnix));
  if (now) return `A change freeze is in force: ${freezeWords(now)}. A Maintenance tech can still start it as an emergency.`;
  if (stops && sure > 0) return 'This folder stops clashing work from starting. Move it, or a Maintenance tech can start it as an emergency.';
  return null;
}

/** The warning for a planned window that falls in a freeze, or null. */
export function freezeWarning(start: string, end: string, zone: string, freezes: readonly Freeze[]): string | null {
  const f = windowInFreeze(start, end, zone, freezes);
  return f ? `Its window falls in a change freeze: ${freezeWords(f)}.` : null;
}
