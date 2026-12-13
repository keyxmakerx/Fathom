// What the kinds a Site owns (a Wi-Fi network, a hostname, a DNS zone) share when they are written: which Site a new one
// belongs to, a Site made in the same batch when the design has none, and the tombstones for a removal. One copy,
// used by `wifi.ts`, `hostnames.ts` and `dns.ts`. Also the two small reads they share about a box: which device a
// container or a published port stands on, and what a device is called.

import { setFieldEntry } from './edit';
import { asString, assertHand, edgesIn, fieldValue, findNode, formatNodeId, parseNodeId, text, withNode, type Document, type Op } from './model';
import { newUlid } from './ulid';

export const isLive = (n: { absentSince?: number } | undefined): boolean => n !== undefined && n.absentSince === undefined;

/** The Site a new thing belongs to: the device's own, else the design's first. Undefined when the design has no Site. */
export function siteFor(doc: Document, deviceId: string | undefined): string | undefined {
  const own = deviceId === undefined ? undefined : edgesIn(doc, deviceId, 'HasDevice').find((e) => isLive(e) && isLive(findNode(doc, e.from)));
  if (own !== undefined) return own.from;
  return doc.nodes.find((n) => isLive(n) && n.id.startsWith('site:'))?.id;
}

/** `siteFor`, or a new Site named "Site" whose two ops are pushed onto `ops`, so it is the same undo step. */
export function siteOrNew(doc: Document, now: number, actor: string, ops: Op[], deviceId: string | undefined): { doc: Document; siteId: string } {
  const found = siteFor(doc, deviceId);
  if (found !== undefined) return { doc, siteId: found };
  const existence = assertHand(doc, { assertedAt: now, assertedBy: actor });
  const siteId = formatNodeId('Site', newUlid(now));
  const name = setFieldEntry(existence.doc, now, actor, siteId, undefined, 'Site.name', text('Site'));
  ops.push({ type: 'add_node', node: siteId, prov: existence.id }, name.op);
  return { doc: withNode(name.doc, { id: siteId, existence: existence.id, fields: { 'Site.name': name.entry } }), siteId };
}

/** `doc` with the nodes and edges marked absent at `now`, and the ops that say so (nodes first). */
export function tombstones(doc: Document, now: number, actor: string, nodes: Set<string>, edges: Set<string>): { doc: Document; ops: Op[] } {
  const working: Document = {
    ...doc,
    nodes: doc.nodes.map((n) => (nodes.has(n.id) ? { ...n, absentSince: now } : n)),
    edges: doc.edges.map((e) => (edges.has(e.id) ? { ...e, absentSince: now } : e)),
  };
  return { doc: working, ops: [...nodes, ...edges].map((element): Op => ({ type: 'tombstone', element, at: now, by: actor })) };
}

/** The kind in a node id, or null when it is not one. */
export function nodeKind(id: string): string | null {
  try {
    return parseNodeId(id).kind;
  } catch {
    return null;
  }
}

/** The device a Device, a Container on it or a PublishedPort of such a container stands for. */
export function hostDeviceOf(doc: Document, id: string): string | undefined {
  switch (nodeKind(id)) {
    case 'Device':
      return id;
    case 'Container':
      return edgesIn(doc, id, 'HasContainer').find((e) => isLive(findNode(doc, e.from)))?.from;
    case 'PublishedPort': {
      const container = edgesIn(doc, id, 'HasPublishedPort').find((e) => isLive(findNode(doc, e.from)))?.from;
      return container === undefined ? undefined : hostDeviceOf(doc, container);
    }
    default:
      return undefined;
  }
}

/** What a device is called on a panel. */
export const deviceLabel = (doc: Document, id: string): string => asString(fieldValue(findNode(doc, id)?.fields ?? {}, 'Device.hostname')) ?? 'an unnamed device';
