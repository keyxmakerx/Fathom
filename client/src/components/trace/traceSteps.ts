// Step through (research-floor-walk, approved 11 Dec 2026): Next and Back walk a trace's hops one at a time, the
// camera frames each, and a card says what happens there. Pure. Every specific on the card is a line the engine
// composed; the idea behind a hop comes from an explainer in `corpus/explainers/`, so its review mark shows. The
// page adds no claim of its own about the flow, and never a verdict.
import type { Explainer } from '../../api/learn';
import type { Document } from '../../document/model';
import { deriveNetworks } from '../../document/networks-derive';
import type { TraceHop, TraceResult } from '../../engine/engine';

/** Which walk a step is on: the trace's own, or one pool member's walk to it or its reply (ADR-0093). */
export type StepLeg = 'main' | 'to' | 'back';

/** Where the stepping stands: a pool member (or none), and the step's place in the whole sequence. */
export interface StepAt {
  member: number | null;
  position: number;
}

export interface Step {
  leg: StepLeg;
  /** The pool member this step walks, or null on the trace's own walk. */
  member: number | null;
  hop: TraceHop;
  /** The walk the hop belongs to, whole: what the canvas draws while this step shows. */
  walk: readonly TraceHop[];
  /** The hop's place in `walk`. */
  index: number;
}

/** Every step, in order: the trace's own hops, then (with a member picked) that member's walk and, when the walk got
 * there, its reply. */
export function stepsOf(result: TraceResult, member: number | null): Step[] {
  const out: Step[] = result.hops.map((hop, index) => ({
    leg: 'main',
    member: null,
    hop,
    walk: result.hops,
    index,
  }));
  const m = member == null ? undefined : result.members[member];
  if (m == null) return out;
  m.to.hops.forEach((hop, index) => out.push({ leg: 'to', member, hop, walk: m.to.hops, index }));
  // A walk to the member that stopped short ends the steps there: the engine traces no reply after it.
  if (m.to.stopped !== '') return out;
  m.back.hops.forEach((hop, index) => out.push({ leg: 'back', member, hop, walk: m.back.hops, index }));
  return out;
}

/** True when a trace has anything to step through. */
export function canStep(result: TraceResult | null): boolean {
  return result != null && (result.hops.length > 1 || result.members.length > 0);
}

/** The steps' place kept inside what there is, after a live edit shortened the walk or dropped the member. */
export function clampStep(result: TraceResult, at: StepAt): StepAt {
  const member = at.member != null && at.member < result.members.length ? at.member : null;
  const count = stepsOf(result, member).length;
  return { member, position: Math.max(0, Math.min(at.position, count - 1)) };
}

/** What the canvas draws for a step: the step's own walk, lit up to and including it, and the hop it frames. */
export function stepCanvas(result: TraceResult, step: Step): { result: TraceResult; revealed: number; focus: number } {
  const drawn = step.leg === 'main' ? result : { ...result, hops: [...step.walk] };
  return { result: drawn, revealed: step.index + 1, focus: step.index };
}

/** The line over the card: "Hop 2 of 4", "Where the walk stops", or a member's leg. */
export function stepHeading(result: TraceResult, step: Step): string {
  const of = step.walk.filter((h) => h.kind !== 'stop').length;
  const where = step.hop.kind === 'stop' ? 'Where the walk stops' : `Hop ${step.hop.n} of ${of}`;
  if (step.leg === 'main' || step.member == null) return where;
  const label = result.members[step.member]?.label ?? '';
  return `${label} · ${step.leg === 'to' ? 'the walk to it' : 'the reply'} · ${where.charAt(0).toLowerCase()}${where.slice(1)}`;
}

/** Each cable the design carries VLANs on, as a trunk (tagged, more than one VLAN) or an access link. */
export function cableModes(doc: Document | null): Map<string, 'trunk' | 'access'> {
  const out = new Map<string, 'trunk' | 'access'>();
  if (doc == null) return out;
  const seen = new Map<string, { trunk: boolean; vlans: Set<number> }>();
  for (const row of deriveNetworks(doc).vlanRows) {
    for (const m of row.members) {
      if (m.cableId == null) continue;
      const e = seen.get(m.cableId) ?? {
        trunk: false,
        vlans: new Set<number>(),
      };
      e.vlans.add(row.vlanId);
      if (m.mode === 'trunk') e.trunk = true;
      seen.set(m.cableId, e);
    }
  }
  for (const [id, e] of seen) out.set(id, e.trunk ? 'trunk' : 'access');
  return out;
}

/** The explainer subject that teaches what happens at a hop, or null where none applies (a cable with no VLAN
 * mode drawn on it). A device that reads policies is a firewall here; any other device
 * on the walk is routing. */
export function stepSubject(hop: TraceHop, modes: ReadonlyMap<string, 'trunk' | 'access'>): string | null {
  switch (hop.kind) {
    case 'start':
      return 'trace.start';
    case 'end':
      return 'trace.end';
    case 'stop':
      return 'trace.stop';
    case 'pool':
      return 'trace.lb-pool';
    case 'switch':
      return 'basics.switch';
    case 'device':
      return hop.scope !== '' || hop.policies.length > 0 || hop.unplaced.length > 0 ? 'basics.firewall-zones' : 'basics.router';
    case 'tunnel':
      return 'ipsec.phase-split';
    case 'cable': {
      // The engine's own title for a pass-through hop; its nodes are the panel's ports, which carry no VLAN mode.
      if (hop.title === 'patch panel') return 'trace.patch-panel';
      for (const id of hop.nodes) {
        const mode = modes.get(id);
        if (mode === 'trunk') return 'basics.trunk';
        if (mode === 'access') return 'basics.access-port';
      }
      return null;
    }
    default:
      return null;
  }
}

/** The explainer for a hop, from those loaded, or null. */
export function stepExplainer(hop: TraceHop, modes: ReadonlyMap<string, 'trunk' | 'access'>, explainers: readonly Explainer[]): Explainer | null {
  const subject = stepSubject(hop, modes);
  if (subject == null) return null;
  return explainers.find((e) => e.subject === subject) ?? null;
}

/** "Learn: switches", the link's words, from the explainer's own title (the part before its colon). */
export function learnWords(e: Explainer): string {
  const title = (e.title ?? e.subject ?? '').split(':')[0]!.trim();
  return `Learn: ${title}`;
}

/** The explainer's one line, on one line. */
export function terseOf(e: Explainer): string {
  return (e.terse ?? '').replace(/\s+/g, ' ').trim();
}
