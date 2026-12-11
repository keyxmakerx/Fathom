/** The Diagram view's By network arrangement (ADR-0095 decisions 2 to 4): each VLAN, each subnet with
 * no VLAN and each VPN mesh a band across the drawing; each device hung from the bands it is on, one ink
 * line per interface with a dot on every band it is on (a trunk is one line through several); a Docker
 * network a short band under its host, its containers hanging below it. Every line starts on a box and
 * ends on a dot. Pure: the design in, bands, boxes and lines out.
 *
 * Boxes sit where a person put them in this arrangement (`ArrangementPin`); an unplaced one lands under
 * the first band it is on. Bands are never placed: they stack from the top. */

import type { Document } from '../../document/model';
import type { NetworksDerived } from '../../document/networks-derive';
import type { OverlayView } from '../../document/overlays';
import { BOX_H, BOX_W, type DiagramBox } from './diagram';

/** Bands are this far apart, rule to rule. */
export const BAND_PITCH = 40;
/** The unplaced boxes' row sits this far under the last band. */
const ROW_GAP = 96;
const BOX_GAP = 48;
/** A band reaches this far past the outermost box on either side, and is at least this wide. */
const BAND_MARGIN = 48;
const BAND_MIN_W = 420;
/** A Docker band sits this far under its host; its containers this far under the band. */
const DOCKER_DROP = 64;
const CONTAINER_DROP = 36;
export const CONTAINER_W = 150;
export const CONTAINER_H = 44;
const CONTAINER_GAP = 16;
const DOCKER_PITCH = 40;

export type BandKind = 'vlan' | 'subnet' | 'docker' | 'vpn';

export interface NetBand {
  key: string;
  kind: BandKind;
  /** "VLAN 10 · Servers", "10.0.50.0/24", "app_net · dock-01", "tailnet". */
  title: string;
  /** The subnet or range in the mono face, when there is one. */
  detail: string | null;
  vlanId: number | null;
  x0: number;
  x1: number;
  /** The band's rule. */
  y: number;
}

export interface NetBox extends DiagramBox {
  /** Placed by hand in this arrangement. */
  placed: boolean;
}

export interface NetContainer {
  id: string;
  name: string;
  detail: string;
  bandKey: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

/** One ink line: from a box (or container) edge to its farthest band, a dot on each band it is on. */
export interface NetLine {
  key: string;
  /** The box or container it hangs from. */
  ownerId: string;
  x: number;
  y0: number;
  y1: number;
  dots: { bandKey: string; y: number }[];
  /** The VLAN ids it carries, for the Links lens. */
  vlanIds: number[];
}

export interface NetLayout {
  bands: NetBand[];
  boxes: NetBox[];
  containers: NetContainer[];
  lines: NetLine[];
  /** Each band's members: box ids and container ids. */
  members: Map<string, Set<string>>;
}

/** The chassis of each device, from `HasChassis`. */
function chassisByDevice(doc: Document): Map<string, string[]> {
  const out = new Map<string, string[]>();
  for (const e of doc.edges) {
    if (e.absentSince !== undefined || !e.id.startsWith('has-chassis:')) continue;
    const list = out.get(e.from) ?? [];
    list.push(e.to);
    out.set(e.from, list);
  }
  return out;
}

/** "172.18.0.3 · :3000" for a container: its address and published host ports. */
function containerDetail(address: string | undefined, ports: readonly { hostPort?: number; containerPort: number }[]): string {
  const bare = address?.split('/')[0];
  const published = ports.map((p) => `:${p.hostPort ?? p.containerPort}`);
  return [bare, published.join(' ')].filter((s) => s != null && s !== '').join(' · ');
}

export interface NetworkLayoutInput {
  doc: Document;
  /** The Diagram's own boxes (`layoutDiagram`): their ids, names and roles; their positions are not used. */
  diagramBoxes: readonly DiagramBox[];
  derived: NetworksDerived;
  overlays: readonly OverlayView[];
  /** Where people put boxes in this arrangement (`arrangementSpots`). */
  spots: ReadonlyMap<string, { x: number; y: number }>;
  /** A box being dragged, drawn where it is now. */
  dragging?: { id: string; x: number; y: number } | null;
  /** A device's name, for a Docker band's title. */
  hostnameOf: (deviceId: string) => string;
}

export function layoutNetworks({ doc, diagramBoxes, derived, overlays, spots, dragging, hostnameOf }: NetworkLayoutInput): NetLayout {
  const chassisOf = chassisByDevice(doc);
  const shown = new Set(diagramBoxes.map((b) => b.id));
  const boxesOfDevice = (deviceId: string) => (chassisOf.get(deviceId) ?? []).filter((c) => shown.has(c));

  // The bands, top to bottom: VLANs by id, subnets with no VLAN by prefix, then VPN meshes.
  type Wide = Omit<NetBand, 'x0' | 'x1' | 'y'> & { interfaces: Map<string, Set<string>> };
  const wide: Wide[] = [];
  const vlanCidrs = new Set(derived.vlanRows.map((r) => r.cidr).filter((c): c is string => c != null));
  const iface = (b: Wide, deviceId: string, key: string) => {
    for (const box of boxesOfDevice(deviceId)) {
      const k = `${box}|${key}`;
      const set = b.interfaces.get(k) ?? new Set<string>();
      set.add(box);
      b.interfaces.set(k, set);
    }
  };
  for (const row of [...derived.vlanRows].sort((a, b) => a.vlanId - b.vlanId || a.key.localeCompare(b.key))) {
    const band: Wide = { key: `vlan:${row.key}`, kind: 'vlan', title: `VLAN ${row.vlanId}${row.name ? ` · ${row.name}` : ''}${row.joined ? '' : ' · not joined'}`, detail: row.cidr ?? null, vlanId: row.vlanId, interfaces: new Map() };
    for (const m of row.members) if (m.container == null) iface(band, m.deviceId, m.interfaceId);
    wide.push(band);
  }
  for (const row of [...derived.subnetRows].sort((a, b) => a.prefix.localeCompare(b.prefix))) {
    if (vlanCidrs.has(row.prefix)) continue;
    // Titled by its prefix; two rows of one prefix (not joined) are told apart by where each starts, as Inventory does.
    const twins = derived.subnetRows.filter((r) => r.prefix === row.prefix).length > 1;
    const band: Wide = { key: `subnet:${row.key}`, kind: 'subnet', title: row.prefix, detail: twins ? `at ${row.label} · not joined` : null, vlanId: null, interfaces: new Map() };
    for (const m of row.members) if (m.container == null) iface(band, m.deviceId, m.interfaceId);
    wide.push(band);
  }
  for (const o of [...overlays].sort((a, b) => a.name.localeCompare(b.name))) {
    const band: Wide = { key: `vpn:${o.id}`, kind: 'vpn', title: `${o.name} · VPN mesh`, detail: o.range, vlanId: null, interfaces: new Map() };
    for (const m of o.members) iface(band, m.deviceId, `vpn:${o.id}`);
    wide.push(band);
  }

  // Every interface of every box, and the bands each is on (a trunk is one interface on many bands).
  const bandIndex = new Map(wide.map((b, i) => [b.key, i]));
  const ifacesOfBox = new Map<string, Map<string, Set<string>>>();
  for (const b of wide) {
    for (const k of b.interfaces.keys()) {
      const [box, key] = [k.slice(0, k.indexOf('|')), k.slice(k.indexOf('|') + 1)];
      const of = ifacesOfBox.get(box) ?? new Map<string, Set<string>>();
      const bands = of.get(key) ?? new Set<string>();
      bands.add(b.key);
      of.set(key, bands);
      ifacesOfBox.set(box, of);
    }
  }
  const firstBand = (box: string) => {
    const of = ifacesOfBox.get(box);
    if (of == null) return Number.POSITIVE_INFINITY;
    return Math.min(...[...of.values()].flatMap((s) => [...s].map((k) => bandIndex.get(k)!)));
  };

  // Docker networks by host box: each a short band under it, its containers below.
  const dockerByBox = new Map<string, NetworksDerived['dockerNetworkRows']>();
  for (const row of derived.dockerNetworkRows) {
    const box = boxesOfDevice(row.hostDeviceId)[0];
    if (box == null) continue;
    dockerByBox.set(box, [...(dockerByBox.get(box) ?? []), row]);
  }
  const dockerSpan = (box: string) => {
    const rows = dockerByBox.get(box) ?? [];
    const most = Math.max(0, ...rows.map((r) => r.containers.length));
    return Math.max(BOX_W, most * (CONTAINER_W + CONTAINER_GAP) - CONTAINER_GAP);
  };

  // Boxes: placed by hand where pinned; the rest in a row under the bands, by the first band each is on.
  const rowY = wide.length * BAND_PITCH + ROW_GAP;
  const order = [...diagramBoxes].sort((a, b) => firstBand(a.id) - firstBand(b.id) || a.hostname.localeCompare(b.hostname) || a.id.localeCompare(b.id));
  let cursor = 0;
  const boxes: NetBox[] = order.map((b) => {
    const at = dragging?.id === b.id ? dragging : spots.get(b.id);
    if (at != null) return { ...b, x: at.x, y: at.y, w: BOX_W, h: BOX_H, placed: true };
    const x = cursor;
    cursor += dockerSpan(b.id) + BOX_GAP;
    return { ...b, x, y: rowY, w: BOX_W, h: BOX_H, placed: false };
  });

  // Bands span the boxes they could reach.
  const left = Math.min(0, ...boxes.map((b) => b.x)) - BAND_MARGIN;
  const right = Math.max(BAND_MIN_W, ...boxes.map((b) => b.x + Math.max(b.w, dockerSpan(b.id)))) + BAND_MARGIN;
  const bands: NetBand[] = wide.map((b, i) => ({ key: b.key, kind: b.kind, title: b.title, detail: b.detail, vlanId: b.vlanId, x0: left, x1: right, y: i * BAND_PITCH }));
  const bandY = new Map(bands.map((b) => [b.key, b.y]));
  const members = new Map<string, Set<string>>(bands.map((b) => [b.key, new Set<string>()]));
  const vlanOf = new Map(bands.map((b) => [b.key, b.vlanId]));

  const lines: NetLine[] = [];
  const containers: NetContainer[] = [];
  for (const box of boxes) {
    const of = ifacesOfBox.get(box.id);
    const list = of == null ? [] : [...of.entries()].sort((a, b) => Math.min(...[...a[1]].map((k) => bandIndex.get(k)!)) - Math.min(...[...b[1]].map((k) => bandIndex.get(k)!)) || a[0].localeCompare(b[0]));
    list.forEach(([key, on], i) => {
      const x = box.x + ((i + 1) * box.w) / (list.length + 1);
      const ys = [...on].map((k) => ({ bandKey: k, y: bandY.get(k)! }));
      for (const k of on) members.get(k)!.add(box.id);
      const vlanIds = [...on].map((k) => vlanOf.get(k)).filter((v): v is number => v != null);
      const above = ys.filter((d) => d.y < box.y + box.h / 2);
      const below = ys.filter((d) => d.y >= box.y + box.h / 2);
      if (above.length > 0) lines.push({ key: `${box.id}|${key}|up`, ownerId: box.id, x, y0: box.y, y1: Math.min(...above.map((d) => d.y)), dots: above, vlanIds });
      if (below.length > 0) lines.push({ key: `${box.id}|${key}|down`, ownerId: box.id, x, y0: box.y + box.h, y1: Math.max(...below.map((d) => d.y)), dots: below, vlanIds });
    });

    // Docker bands under their host, each with its containers hanging below it.
    let y = box.y + box.h + DOCKER_DROP;
    for (const row of dockerByBox.get(box.id) ?? []) {
      const key = `docker:${row.containerNetworkId}`;
      const span = dockerSpan(box.id);
      bands.push({ key, kind: 'docker', title: `${row.name} · ${hostnameOf(row.hostDeviceId)}`, detail: row.subnets[0] ?? null, vlanId: null, x0: box.x - 16, x1: box.x + span + 16, y });
      members.set(key, new Set([box.id]));
      const hostX = box.x + box.w / 2;
      lines.push({ key: `${box.id}|${key}`, ownerId: box.id, x: hostX, y0: box.y + box.h, y1: y, dots: [{ bandKey: key, y }], vlanIds: [] });
      row.containers.forEach((c, i) => {
        const cx = box.x + i * (CONTAINER_W + CONTAINER_GAP);
        const cy = y + CONTAINER_DROP;
        containers.push({ id: c.containerId, name: c.name, detail: containerDetail(c.address, c.publishedPorts), bandKey: key, x: cx, y: cy, w: CONTAINER_W, h: CONTAINER_H });
        members.get(key)!.add(c.containerId);
        lines.push({ key: `${c.containerId}|${key}`, ownerId: c.containerId, x: cx + CONTAINER_W / 2, y0: cy, y1: y, dots: [{ bandKey: key, y }], vlanIds: [] });
      });
      y += CONTAINER_DROP + (row.containers.length > 0 ? CONTAINER_H : 0) + DOCKER_PITCH;
    }
  }
  return { bands, boxes, containers, lines, members };
}

/** The line check (d42 brief): every line ends on a dot on a band it names and starts on the edge of its
 * box or container. Returns what fails, for a test to print. */
export function looseLines(layout: NetLayout): string[] {
  const owners = new Map<string, { x: number; y: number; w: number; h: number }>([...layout.boxes, ...layout.containers].map((b) => [b.id, b]));
  const bands = new Map(layout.bands.map((b) => [b.key, b]));
  const out: string[] = [];
  for (const l of layout.lines) {
    const o = owners.get(l.ownerId);
    if (o == null || l.x < o.x || l.x > o.x + o.w || (l.y0 !== o.y && l.y0 !== o.y + o.h)) out.push(`${l.key}: does not start on its box`);
    if (!l.dots.some((d) => d.y === l.y1)) out.push(`${l.key}: does not end on a dot`);
    for (const d of l.dots) {
      const b = bands.get(d.bandKey);
      if (b == null || b.y !== d.y || l.x < b.x0 || l.x > b.x1) out.push(`${l.key}: a dot off band ${d.bandKey}`);
    }
  }
  return out;
}
