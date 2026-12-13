// Where everything inside a hypervisor goes on its Inside stop (ADR-0103, card d57, mockup
// d57-3): the jacks at the edge, the bonds and interfaces a bridge rides on, each bridge (a
// VLAN-aware one as a small switch), and the guests as cards with a jack per virtual NIC. Pure, no
// React: every line is worked out from the boxes it joins, so it starts and ends on them.

import { bridgesOf, guestsOf, type BridgeView, type GuestView } from '../../document/guests';
import { edgesOut, type Document } from '../../document/model';
import type { PortView } from '../../document/view';

export interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface JackItem extends Box {
  id: string;
  label: string;
}

export interface PortItem extends Box {
  id: string;
  name: string;
  words: string;
}

export interface BridgeItem extends Box {
  id: string;
  name: string;
  vlanAware: boolean;
  /** How many guest NICs plug into it: the small switch's ports. */
  plugged: number;
}

export interface NicItem {
  id: string;
  text: string;
  /** The NIC's jack on the card's edge; `null` when it plugs into nothing drawn here. */
  jack: Box | null;
  y: number;
}

export interface GuestItem extends Box {
  id: string;
  name: string;
  sub: string;
  /** Not running: drawn grey. */
  quiet: boolean;
  nics: NicItem[];
}

/** A link inside the box. Virtual, so it has no sheath colour. `from` and `to` are the points on
 * the two boxes it joins. */
export interface LineItem {
  id: string;
  from: { x: number; y: number };
  to: { x: number; y: number };
  d: string;
}

export interface HypervisorLayout {
  width: number;
  height: number;
  jacks: JackItem[];
  ports: PortItem[];
  bridges: BridgeItem[];
  guests: GuestItem[];
  lines: LineItem[];
}

const PAD = 20;
const JACK_W = 28;
const JACK_H = 26;
const PORT_X = 76;
const PORT_W = 132;
const PORT_H = 46;
const PORT_GAP = 12;
const BR_X = 262;
const BR_W = 148;
const BR_H = 66;
const G_X = 478;
const G_W = 250;
const G_HEAD = 24;
const NIC_ROW = 18;
const G_PAD = 8;
const G_GAP = 14;
const GROUP_GAP = 28;
const NIC_JACK = 8;

/** Whether a guest is a guest on this device: what the Inside stop draws instead of a firewall's zones. */
export function hasHypervisorInside(doc: Document, deviceId: string): boolean {
  return guestsOf(doc, deviceId).length > 0 || bridgesOf(doc, deviceId).length > 0;
}

function curve(from: { x: number; y: number }, to: { x: number; y: number }): string {
  const dx = Math.max(16, (to.x - from.x) / 2);
  return `M ${from.x} ${from.y} C ${from.x + dx} ${from.y}, ${to.x - dx} ${to.y}, ${to.x} ${to.y}`;
}

function guestSub(g: GuestView): string {
  const what = g.template ? 'template' : g.type === 'container' ? 'CT' : 'VM';
  return `${what} ${g.vmid ?? ''}${g.state && !g.template ? ` · ${g.state}` : ''}`.replace(/ {2,}/g, ' ');
}

function nicText(n: GuestView['nics'][number]): string {
  const parts = [n.name];
  if (n.on === null) parts.push('on nothing');
  else parts.push(n.tag !== null ? `tag ${n.tag}` : 'untagged');
  const addr = n.addresses[0]?.split('/')[0];
  if (addr) parts.push(addr);
  return parts.join(' · ');
}

/** The jack labels of the ports an interface is tied to (`Occupies`). */
function jacksOf(doc: Document, interfaceId: string, jacks: ReadonlyMap<string, JackItem>): JackItem[] {
  return edgesOut(doc, interfaceId, 'Occupies')
    .map((e) => jacks.get(e.to))
    .filter((j): j is JackItem => j !== undefined);
}

export function hypervisorLayout(doc: Document, deviceId: string, ports: readonly PortView[]): HypervisorLayout {
  const jacks: JackItem[] = ports.map((p, i) => ({ id: p.id, label: p.label, x: 0, y: PAD + i * JACK_H, w: JACK_W, h: JACK_H }));
  const jackById = new Map(jacks.map((j) => [j.id, j]));
  const bridges = bridgesOf(doc, deviceId);
  const guests = guestsOf(doc, deviceId);
  const bridgeIds = new Set(bridges.map((b) => b.id));

  // Guests grouped by the bridge their first NIC plugs into; the rest after.
  const groups = new Map<string | null, GuestView[]>();
  for (const b of bridges) groups.set(b.id, []);
  for (const g of guests) {
    const on = g.nics.find((n) => n.on !== null && bridgeIds.has(n.on))?.on ?? null;
    if (!groups.has(on)) groups.set(on, []);
    groups.get(on)!.push(g);
  }

  const out: HypervisorLayout = { width: G_X + G_W + PAD, height: 0, jacks, ports: [], bridges: [], guests: [], lines: [] };
  const nicJack = new Map<string, { box: Box; y: number }>();
  let y = PAD;

  const placeGuests = (list: GuestView[], top: number): number => {
    let at = top;
    for (const g of list) {
      const rows = Math.max(1, g.nics.length);
      const h = G_HEAD + rows * NIC_ROW + G_PAD;
      const nics: NicItem[] = g.nics.map((n, i) => {
        const rowY = at + G_HEAD + i * NIC_ROW + NIC_ROW / 2;
        const jack = n.on !== null && bridgeIds.has(n.on) ? { x: G_X - NIC_JACK / 2, y: rowY - NIC_JACK / 2, w: NIC_JACK, h: NIC_JACK } : null;
        if (jack) nicJack.set(n.id, { box: jack, y: rowY });
        return { id: n.id, text: nicText(n), jack, y: rowY };
      });
      out.guests.push({ id: g.id, name: g.name, sub: guestSub(g), quiet: g.state !== 'running' || g.template, x: G_X, y: at, w: G_W, h, nics });
      at += h + G_GAP;
    }
    return list.length > 0 ? at - G_GAP : top;
  };

  const drawBridge = (b: BridgeView, list: GuestView[]) => {
    const top = y;
    const guestsBottom = placeGuests(list, top);
    const groupH = Math.max(BR_H, guestsBottom - top);
    const brY = top + Math.max(0, (groupH - BR_H) / 2);
    const plugged = guests.flatMap((g) => g.nics.filter((n) => n.on === b.id));
    const bridge: BridgeItem = { id: b.id, name: b.name, vlanAware: b.vlanAware, plugged: plugged.length, x: BR_X, y: brY, w: BR_W, h: BR_H };
    out.bridges.push(bridge);

    // What it rides on, centred on it.
    const portsH = b.ports.length * PORT_H + Math.max(0, b.ports.length - 1) * PORT_GAP;
    let py = brY + BR_H / 2 - portsH / 2;
    py = Math.max(top, py);
    let bottom = Math.max(top + groupH, brY + BR_H);
    b.ports.forEach((p, i) => {
      const tied = p.bond ? p.bond.members.flatMap((m) => jacksOf(doc, m.id, jackById)) : jacksOf(doc, p.id, jackById);
      const words = p.bond
        ? `${p.bond.mode === 'lacp' ? 'LACP' : 'bond'} · ${tied.length > 0 ? `ports ${tied.map((j) => j.label).join(', ')}` : p.bond.members.map((m) => m.name).join(', ') || 'no members'}`
        : tied.length > 0
          ? `port ${tied.map((j) => j.label).join(', ')}`
          : 'not tied to a jack';
      const item: PortItem = { id: p.id, name: p.name, words, x: PORT_X, y: py, w: PORT_W, h: PORT_H };
      out.ports.push(item);
      const mid = { x: PORT_X, y: py + PORT_H / 2 };
      tied.forEach((j, k) => {
        const from = { x: j.x + j.w, y: j.y + j.h / 2 };
        const to = { x: mid.x, y: py + ((k + 1) * PORT_H) / (tied.length + 1) };
        out.lines.push({ id: `${j.id}>${p.id}`, from, to, d: curve(from, to) });
      });
      const from = { x: PORT_X + PORT_W, y: py + PORT_H / 2 };
      const to = { x: BR_X, y: brY + ((i + 1) * BR_H) / (b.ports.length + 1) };
      out.lines.push({ id: `${p.id}>${b.id}`, from, to, d: curve(from, to) });
      py += PORT_H + PORT_GAP;
      bottom = Math.max(bottom, py - PORT_GAP);
    });

    y = bottom + GROUP_GAP;
  };

  for (const b of bridges) drawBridge(b, groups.get(b.id) ?? []);
  const loose = groups.get(null) ?? [];
  if (loose.length > 0) y = placeGuests(loose, y) + GROUP_GAP;

  // Each NIC to its bridge, once every card is placed: a guest's second NIC may be on another bridge.
  for (const bridge of out.bridges) {
    const plugged = guests.flatMap((g) => g.nics.filter((n) => n.on === bridge.id && nicJack.has(n.id)));
    plugged.forEach((n, k) => {
      const at = nicJack.get(n.id)!;
      const from = { x: bridge.x + bridge.w, y: bridge.y + ((k + 1) * bridge.h) / (plugged.length + 1) };
      const to = { x: at.box.x, y: at.y };
      out.lines.push({ id: `${bridge.id}>${n.id}`, from, to, d: curve(from, to) });
    });
  }

  out.height = Math.max(y - GROUP_GAP + PAD, PAD * 2 + jacks.length * JACK_H, 120);
  return out;
}
