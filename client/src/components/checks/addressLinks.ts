// Links between separately pasted configs, from their addresses alone (card research-engines-pastes, pick A,
// approved 2026-12-11; research in briefs/research/correlation-across-pastes.md). Each paste lands on its own device;
// this notices when two devices' configs describe two ends of one thing and says so in Checks. It never joins them
// itself (ADR-0010, ADR-0046): the one write it offers is an ordinary cable through `connectPorts`, one undo step.
//
// Four signals, all exact, so there is nothing to tune:
// - two interfaces on different devices, alone together in one /30 or /31 (RFC 3021 allows 31-bit masks on
//   point-to-point links): probably cabled, or on one link;
// - a static route whose next hop is another device's address: a routing neighbour;
// - an IKE gateway whose peer is another device's address: the two ends of one VPN;
// - the same address on two devices: not a link, a clash.
// A wider network shared by two devices (a /24) is "the same network", not a cable, and is not offered.
import { useMemo } from 'react';

import { connectPorts } from '../../document/cables';
import { foldIntoOneBatch } from '../../document/bulk';
import { edgesOut, findNode, parseNodeId, readDeviceFields, type Document, type GraphNode } from '../../document/model';
import { portPairState, type SuggestionState } from '../../document/neighbours';
import { instancesOf } from '../../document/routes';
import type { CheckFinding } from '../../engine/engine';
import { formatIp, parseCidrBig, parseIp } from '../organisation/ipPlanModel';
import { drawnAddresses, type AddressOnInterface } from './ipPlanChecks';

const SOURCE = {
  title: 'IETF, RFC 3021, Using 31-Bit Prefixes on IPv4 Point-to-Point Links (December 2000)',
  url: 'https://www.rfc-editor.org/rfc/rfc3021',
  note: 'Cited by the research for card research-engines-pastes, 11 Dec 2026. Two addresses alone in a /30 or /31 are the two ends of one link.',
};
const DEFINITIONAL = { title: '', url: '', note: 'Read from the addresses the two configs already hold; nothing is guessed.' };
const CONCEPT = 'links from addresses';
/** The batch name an accepted cable carries, so Undo says what it takes back. */
export const ADDRESS_CABLE_LABEL = 'Cable from addresses';

/** One end: an address on an interface, or a device that names it (a route, a VPN gateway). */
export interface LinkEnd {
  deviceId: string;
  deviceName: string;
  /** `ge-0/0/1.0`, or what names the address on a device that only points at it. */
  where: string;
  address: string;
  pasted: boolean;
}

export type AddressLink =
  | { kind: 'point-to-point'; key: string; network: string; a: LinkEnd; b: LinkEnd; aPortId: string | null; bPortId: string | null; state: SuggestionState | 'no-port'; why: string | null }
  | { kind: 'next-hop'; key: string; destination: string; a: LinkEnd; b: LinkEnd }
  | { kind: 'vpn-peer'; key: string; gateway: string; a: LinkEnd; b: LinkEnd; mutual: boolean }
  | { kind: 'same-address'; key: string; address: string; ends: LinkEnd[] };

function live(doc: Document, id: string | undefined): GraphNode | undefined {
  if (id === undefined) return undefined;
  const n = findNode(doc, id);
  return n && n.absentSince === undefined ? n : undefined;
}

function str(node: GraphNode | undefined, key: string): string | undefined {
  const e = node?.fields[key];
  return e && e.presence === 'set' && typeof e.value === 'string' ? e.value : undefined;
}

const pastedNode = (doc: Document, n: GraphNode): boolean => doc.provenance.find((p) => p.id === n.existence)?.origin.kind === 'parsed';

/** An address as one comparable key, mask dropped: `v4:167772161`. */
function ipKey(text: string): string | null {
  const ip = parseIp(text.split('/')[0] ?? '');
  return ip === undefined ? null : `${ip.v6 ? 'v6' : 'v4'}:${ip.n}`;
}

const endOf = (a: AddressOnInterface): LinkEnd => ({ deviceId: a.deviceId, deviceName: a.deviceName, where: a.interfaceLabel, address: a.value, pasted: a.pasted });

/** The one physical port an interface sits on, if it sits on exactly one. */
function portOf(doc: Document, interfaceId: string): string | null {
  const ports = edgesOut(doc, interfaceId, 'Occupies').filter((e) => e.absentSince === undefined && live(doc, e.to) !== undefined);
  return ports.length === 1 ? ports[0]!.to : null;
}

/** A device's addresses that a route or a gateway names, by `ipKey`. */
type ByIp = Map<string, AddressOnInterface[]>;

type VpnLink = Extract<AddressLink, { kind: 'vpn-peer' }>;

function pointToPoint(doc: Document, addresses: readonly AddressOnInterface[]): AddressLink[] {
  const byNet = new Map<string, AddressOnInterface[]>();
  for (const a of addresses) {
    const net = parseCidrBig(a.value);
    if (net === undefined || net.v6 || (net.len !== 30 && net.len !== 31)) continue;
    const k = `${net.lo}/${net.len}`;
    byNet.set(k, [...(byNet.get(k) ?? []), a]);
  }
  const out: AddressLink[] = [];
  for (const [k, group] of byNet) {
    // Exactly two, on two devices, at two addresses: anything else is not one link Fathom can name.
    if (group.length !== 2) continue;
    const [x, y] = group as [AddressOnInterface, AddressOnInterface];
    if (x.deviceId === y.deviceId || ipKey(x.value) === ipKey(y.value)) continue;
    const [a, b] = x.deviceName.localeCompare(y.deviceName, undefined, { numeric: true }) <= 0 ? [x, y] : [y, x];
    const [lo, len] = k.split('/');
    const network = `${formatIp(false, BigInt(lo!))}/${len}`;
    const aPortId = portOf(doc, a.interfaceId);
    const bPortId = portOf(doc, b.interfaceId);
    const aWords = `${a.deviceName} ${a.interfaceLabel}`;
    const bWords = `${b.deviceName} ${b.interfaceLabel}`;
    const pair =
      aPortId === null
        ? { state: 'no-port' as const, why: `${aWords} is not on one drawn port, so the cable is left for you.` }
        : bPortId === null
          ? { state: 'no-port' as const, why: `${bWords} is not on one drawn port, so the cable is left for you.` }
          : portPairState(doc, aPortId, bPortId, aWords, bWords);
    out.push({ kind: 'point-to-point', key: `p2p:${a.addressNodeId}|${b.addressNodeId}`, network, a: endOf(a), b: endOf(b), aPortId, bPortId, ...pair });
  }
  return out;
}

function nextHops(doc: Document, byIp: ByIp): AddressLink[] {
  const out: AddressLink[] = [];
  for (const d of doc.nodes) {
    if (d.absentSince !== undefined || parseNodeId(d.id).kind !== 'Device') continue;
    const name = readDeviceFields(d).hostname || 'unnamed';
    for (const inst of instancesOf(doc, d.id)) {
      for (const e of edgesOut(doc, inst.id, 'HasStaticRoute')) {
        const r = e.absentSince === undefined ? live(doc, e.to) : undefined;
        const hops = r?.fields['StaticRoute.next_hop'];
        if (!r || !hops || hops.presence !== 'set' || !Array.isArray(hops.value)) continue;
        const destination = str(r, 'StaticRoute.destination') ?? '?';
        for (const h of hops.value) {
          const via = h && typeof h === 'object' && typeof (h as Record<string, unknown>).address === 'string' ? ((h as Record<string, unknown>).address as string) : null;
          const k = via === null ? null : ipKey(via);
          for (const there of k === null ? [] : (byIp.get(k) ?? [])) {
            if (there.deviceId === d.id) continue;
            out.push({
              kind: 'next-hop',
              key: `hop:${r.id}|${there.addressNodeId}`,
              destination,
              a: { deviceId: d.id, deviceName: name, where: `route to ${destination}`, address: via!, pasted: pastedNode(doc, r) },
              b: endOf(there),
            });
          }
        }
      }
    }
  }
  return out;
}

function vpnPeers(doc: Document, byIp: ByIp): VpnLink[] {
  const out: VpnLink[] = [];
  for (const d of doc.nodes) {
    if (d.absentSince !== undefined || parseNodeId(d.id).kind !== 'Device') continue;
    const name = readDeviceFields(d).hostname || 'unnamed';
    for (const e of edgesOut(doc, d.id, 'HasIkeGateway')) {
      const g = e.absentSince === undefined ? live(doc, e.to) : undefined;
      const peer = g?.fields['IkeGateway.peer'];
      const address = peer && peer.presence === 'set' && peer.value && typeof peer.value === 'object' ? (peer.value as Record<string, unknown>).address : undefined;
      if (!g || typeof address !== 'string') continue;
      const gateway = str(g, 'IkeGateway.name') ?? 'IKE gateway';
      const k = ipKey(address);
      for (const there of k === null ? [] : (byIp.get(k) ?? [])) {
        if (there.deviceId === d.id) continue;
        out.push({
          kind: 'vpn-peer',
          key: `vpn:${g.id}|${there.addressNodeId}`,
          gateway,
          a: { deviceId: d.id, deviceName: name, where: `IKE gateway ${gateway}`, address, pasted: pastedNode(doc, g) },
          b: endOf(there),
          mutual: false,
        });
      }
    }
  }
  // Two gateways pointing at each other are one VPN: said once, from the first device by name.
  const pairs = new Set(out.map((l) => `${l.a.deviceId}|${l.b.deviceId}`));
  return out.flatMap((l) => {
    const mutual = pairs.has(`${l.b.deviceId}|${l.a.deviceId}`);
    if (mutual && l.a.deviceName.localeCompare(l.b.deviceName, undefined, { numeric: true }) > 0) return [];
    return [{ ...l, mutual } satisfies VpnLink];
  });
}

/** Every link the design's addresses imply, in a stable order. */
export function addressLinks(doc: Document): AddressLink[] {
  const addresses = drawnAddresses(doc);
  const byIp: ByIp = new Map();
  for (const a of addresses) {
    const k = ipKey(a.value);
    if (k !== null) byIp.set(k, [...(byIp.get(k) ?? []), a]);
  }
  const same: AddressLink[] = [];
  for (const group of byIp.values()) {
    const devices = new Set(group.map((a) => a.deviceId));
    if (devices.size < 2) continue;
    const first = group[0]!;
    same.push({ kind: 'same-address', key: `same:${group.map((a) => a.addressNodeId).join('|')}`, address: first.value.split('/')[0]!, ends: group.map(endOf) });
  }
  return [...same, ...pointToPoint(doc, addresses), ...nextHops(doc, byIp), ...vpnPeers(doc, byIp)];
}

/** The cable a point-to-point link suggests, written as one undo step; the document unchanged when it is not ready. */
export function acceptAddressCable(doc: Document, link: AddressLink, opts?: { actor?: string; now?: number }): Document {
  if (link.kind !== 'point-to-point' || link.state !== 'ready' || link.aPortId === null || link.bPortId === null) return doc;
  const from = doc.batches.length;
  const next = foldIntoOneBatch(connectPorts(doc, link.aPortId, link.bPortId, {}, opts), from, ADDRESS_CABLE_LABEL);
  const last = next.batches[from];
  return last === undefined || last.label === ADDRESS_CABLE_LABEL ? next : { ...next, batches: [...next.batches.slice(0, from), { ...last, label: ADDRESS_CABLE_LABEL }] };
}

const at = (e: LinkEnd) => `${e.deviceName} ${e.where}`;
const fromWhat = (a: LinkEnd, b: LinkEnd) =>
  a.pasted && b.pasted ? 'Both come from pasted configs.' : a.pasted || b.pasted ? 'One comes from a pasted config, the other was typed.' : 'Both were typed.';

/** Checks findings for the links. `apply` writes a document (the place's own `applyDocChange`); without it no
 * finding offers a button. */
export function addressLinkFindings(doc: Document, links: readonly AddressLink[], apply?: (next: Document) => void, actor?: string): CheckFinding[] {
  // A link already cabled says nothing new.
  return links.filter((l) => !(l.kind === 'point-to-point' && l.state === 'cabled')).map((link): CheckFinding => {
    switch (link.kind) {
      case 'same-address':
        return {
          rule: 'address-link.same-address',
          severity: 'warn',
          title: `${link.address} is on ${link.ends.length} devices`,
          fix: 'Give each device its own address, unless it is a shared virtual address (VRRP, CARP) Fathom does not record.',
          why: `${link.ends.map(at).join(', and ')} all hold ${link.address}. Two devices answering for one address take each other's traffic.`,
          concept: CONCEPT,
          source: DEFINITIONAL,
          elements: link.ends.map((e) => ({ id: e.deviceId, name: e.deviceName })),
        };
      case 'point-to-point': {
        const ready = link.state === 'ready' && apply !== undefined;
        return {
          rule: 'address-link.point-to-point',
          severity: 'idea',
          title: `${at(link.a)} and ${at(link.b)} are probably cabled`,
          fix: ready ? 'Add the cable if they are joined directly; leave it if a switch sits between them.' : (link.why ?? 'Nothing to do.'),
          why: `${at(link.a)} has ${link.a.address} and ${at(link.b)} has ${link.b.address}, the only two addresses in ${link.network}, so they are the two ends of one link. ${fromWhat(link.a, link.b)}`,
          concept: CONCEPT,
          source: SOURCE,
          elements: [
            { id: link.a.deviceId, name: link.a.deviceName },
            { id: link.b.deviceId, name: link.b.deviceName },
          ],
          actions: ready
            ? [
                {
                  label: 'Add the cable',
                  run: async () => {
                    const next = acceptAddressCable(doc, link, { actor, now: Date.now() });
                    if (next === doc) return 'That cable can no longer be added.';
                    apply(next);
                    return `Cabled ${at(link.a)} to ${at(link.b)}. Undo takes it back.`;
                  },
                },
              ]
            : undefined,
        };
      }
      case 'next-hop':
        return {
          rule: 'address-link.next-hop',
          severity: 'idea',
          title: `${link.a.deviceName} routes ${link.destination} through ${link.b.deviceName}`,
          fix: `A trace crosses from ${link.a.deviceName} to ${link.b.deviceName} once a cable or a switch joins them in the drawing.`,
          why: `${link.a.deviceName}'s route to ${link.destination} goes via ${link.a.address}, which is ${at(link.b)}. ${fromWhat(link.a, link.b)}`,
          concept: CONCEPT,
          source: DEFINITIONAL,
          elements: [
            { id: link.a.deviceId, name: link.a.deviceName },
            { id: link.b.deviceId, name: link.b.deviceName },
          ],
        };
      case 'vpn-peer':
        return {
          rule: 'address-link.vpn-peer',
          severity: 'idea',
          title: link.mutual ? `${link.a.deviceName} and ${link.b.deviceName} are the two ends of one VPN` : `${link.a.deviceName}'s VPN ${link.gateway} ends on ${link.b.deviceName}`,
          fix: link.mutual
            ? 'Nothing to fix. Fathom does not draw a VPN between two devices yet; this says where each one ends.'
            : `${link.b.deviceName} has no gateway pointing back at ${link.a.deviceName}. Add one there, or check the peer address.`,
          why: `${link.a.deviceName}'s IKE gateway ${link.gateway} has its peer at ${link.a.address}, which is ${at(link.b)}. ${fromWhat(link.a, link.b)}`,
          concept: CONCEPT,
          source: DEFINITIONAL,
          elements: [
            { id: link.a.deviceId, name: link.a.deviceName },
            { id: link.b.deviceId, name: link.b.deviceName },
          ],
        };
    }
  });
}

/** The findings for a place's Checks panel, worked out again only when the document changes. */
export function useAddressLinkFindings(doc: Document | null, apply?: (next: Document) => void, actor?: string): CheckFinding[] {
  return useMemo(() => (doc === null ? [] : addressLinkFindings(doc, addressLinks(doc), apply, actor)), [doc, apply, actor]);
}
