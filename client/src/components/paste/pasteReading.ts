// MOD-9 (#413): what a pasted config bound besides its interfaces and their
// addresses, for the paste card to list: the static routes (each destination and
// where it goes) and a count of firewall rules and of NAT rules. Read off the
// design the engine returned, from the nodes the paste made (ids the design
// before it did not hold), so nothing here parses text and nothing pasted is
// kept: a rule's name and words stay in the design, not in the card.

import { hopWords } from '../../document/routes';
import { parseNodeId, type Document, type GraphNode } from '../../document/model';

export interface PasteRoute {
  destination: string;
  /** In words: "via 10.10.10.254". */
  via: string;
}

export interface PasteReading {
  routes: PasteRoute[];
  /** Firewall rules, then NAT rules; a kind the paste made none of is left out. */
  counts: { label: string; count: number }[];
}

const COUNTED: readonly { kind: string; one: string; many: string }[] = [
  { kind: 'SecurityPolicy', one: 'firewall rule', many: 'firewall rules' },
  { kind: 'NatRule', one: 'NAT rule', many: 'NAT rules' },
];

function made(doc: Document, before: ReadonlySet<string>): GraphNode[] {
  return doc.nodes.filter((n) => n.absentSince === undefined && !before.has(n.id));
}

/** What `after` holds, of these kinds, that `before` did not. Both are the same design, one paste apart. */
export function readingOf(after: Document, before: Document): PasteReading {
  const known = new Set(before.nodes.map((n) => n.id));
  const nodes = made(after, known);
  const routes: PasteRoute[] = [];
  for (const n of nodes) {
    if (parseNodeId(n.id).kind !== 'StaticRoute') continue;
    const dest = n.fields['StaticRoute.destination'];
    const hops = n.fields['StaticRoute.next_hop'];
    routes.push({
      destination: dest && dest.presence === 'set' && typeof dest.value === 'string' ? dest.value : '?',
      via: hops && hops.presence === 'set' ? hopWords(after, hops.value) : 'no next hop',
    });
  }
  routes.sort((a, b) => a.destination.localeCompare(b.destination, undefined, { numeric: true }));
  const counts: PasteReading['counts'] = [];
  for (const c of COUNTED) {
    const count = nodes.filter((n) => parseNodeId(n.id).kind === c.kind).length;
    if (count > 0) counts.push({ label: count === 1 ? c.one : c.many, count });
  }
  return { routes, counts };
}
