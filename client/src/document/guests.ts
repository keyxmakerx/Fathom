// ADR-0095: guests on a hypervisor. A `Guest` is owned by its node (`HasGuest`) and owns its
// virtual NICs (`HasGuestNic`); each NIC plugs into an interface on the node (`VNicOn`),
// normally a bridge (an `Interface` of form `bridge`) that rides on a bond or on one jack's
// interface (`BridgePort`). The writers add to a `Build`, so a review's whole accept is one batch
// and one undo. Reads are total: a document that says nothing of a field gives `null`.

import { cascadeRemoval } from './cascade';
import { addEdge, addNode, clearNodeField, setNodeField, tombstone, type Build } from './freeform';
import {
  asNumber,
  asString,
  edgesIn,
  edgesOut,
  fieldValue,
  findNode,
  identifier,
  interfaceAddress,
  interfaceName,
  macAddress,
  parseNodeId,
  text,
  token,
  uint,
  vlanId,
  type Document,
  type GraphNode,
} from './model';

export type GuestType = 'vm' | 'container';
export type GuestState = 'running' | 'stopped' | 'paused' | 'other';

/** One virtual NIC as a reading states it. `bridge` names the node's interface it plugs into. */
export interface NicFacts {
  name: string;
  mac: string | null;
  tag: number | null;
  addresses: readonly string[];
  bridge: string | null;
}

/** One guest as a reading states it. `nics` is `null` when its config was not read: the NICs the
 * design has are then left as they are. */
export interface GuestFacts {
  name: string;
  vmid: number;
  type: GuestType;
  state: GuestState | null;
  template: boolean;
  nics: readonly NicFacts[] | null;
}

export interface NicView {
  id: string;
  name: string;
  mac: string | null;
  tag: number | null;
  addresses: string[];
  /** The interface it plugs into, and that interface's name. */
  on: string | null;
  onName: string | null;
}

export interface GuestView {
  id: string;
  host: string;
  name: string;
  vmid: number | null;
  type: GuestType | null;
  state: GuestState | null;
  template: boolean;
  nics: NicView[];
}

/** What a bridge rides on: a bond with its members, or one interface. */
export interface BridgePortView {
  id: string;
  name: string;
  bond: { mode: 'lacp' | 'other' | null; members: { id: string; name: string }[] } | null;
}

export interface BridgeView {
  id: string;
  name: string;
  vlanAware: boolean;
  ports: BridgePortView[];
}

function live(doc: Document, id: string): GraphNode | undefined {
  const n = findNode(doc, id);
  return n && n.absentSince === undefined ? n : undefined;
}

const str = (n: GraphNode, key: string): string | null => asString(fieldValue(n.fields, key)) ?? null;
const num = (n: GraphNode, key: string): number | null => {
  const v = fieldValue(n.fields, key);
  const parsed = typeof v === 'string' ? Number(v) : asNumber(v);
  return parsed === undefined || !Number.isFinite(parsed) ? null : parsed;
};

function nicView(doc: Document, n: GraphNode): NicView {
  const on = edgesOut(doc, n.id, 'VNicOn')[0]?.to ?? null;
  const target = on !== null ? live(doc, on) : undefined;
  const raw = fieldValue(n.fields, 'GuestNic.address');
  return {
    id: n.id,
    name: str(n, 'GuestNic.name') ?? '',
    mac: str(n, 'GuestNic.mac'),
    tag: num(n, 'GuestNic.vlan_tag'),
    addresses: Array.isArray(raw) ? raw.filter((a): a is string => typeof a === 'string') : [],
    on: target ? on : null,
    onName: target ? (str(target, 'Interface.name') ?? str(target, 'AggregateInterface.name')) : null,
  };
}

const TYPES: readonly GuestType[] = ['vm', 'container'];
const STATES: readonly GuestState[] = ['running', 'stopped', 'paused', 'other'];

function guestView(doc: Document, host: string, n: GraphNode): GuestView {
  const type = str(n, 'Guest.guest_type');
  const state = str(n, 'Guest.state');
  return {
    id: n.id,
    host,
    name: str(n, 'Guest.name') ?? '',
    vmid: num(n, 'Guest.vmid'),
    type: (TYPES as readonly string[]).includes(type ?? '') ? (type as GuestType) : null,
    state: (STATES as readonly string[]).includes(state ?? '') ? (state as GuestState) : null,
    template: fieldValue(n.fields, 'Guest.template') === true,
    nics: edgesOut(doc, n.id, 'HasGuestNic')
      .map((e) => live(doc, e.to))
      .filter((x): x is GraphNode => x !== undefined)
      .map((x) => nicView(doc, x))
      .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true })),
  };
}

/** The guests a device runs, by number. */
export function guestsOf(doc: Document, deviceId: string): GuestView[] {
  return edgesOut(doc, deviceId, 'HasGuest')
    .map((e) => live(doc, e.to))
    .filter((x): x is GraphNode => x !== undefined)
    .map((n) => guestView(doc, deviceId, n))
    .sort((a, b) => (a.vmid ?? 0) - (b.vmid ?? 0));
}

function interfacesOf(doc: Document, deviceId: string): GraphNode[] {
  return edgesOut(doc, deviceId, 'HasInterface')
    .map((e) => live(doc, e.to))
    .filter((x): x is GraphNode => x !== undefined);
}

function nameOf(n: GraphNode): string {
  return str(n, 'Interface.name') ?? str(n, 'AggregateInterface.name') ?? '';
}

/** The device's interface of that name, of any kind a bridge or a NIC may reach. */
export function interfaceNamed(doc: Document, deviceId: string, name: string): GraphNode | undefined {
  return interfacesOf(doc, deviceId).find((n) => nameOf(n) === name);
}

/** The bridges on a device, with what each rides on. */
export function bridgesOf(doc: Document, deviceId: string): BridgeView[] {
  return interfacesOf(doc, deviceId)
    .filter((n) => parseNodeId(n.id).kind === 'Interface' && str(n, 'Interface.form') === 'bridge')
    .map((n) => ({
      id: n.id,
      name: nameOf(n),
      vlanAware: fieldValue(n.fields, 'Interface.vlan_aware') === true,
      ports: edgesIn(doc, n.id, 'BridgePort')
        .map((e) => live(doc, e.from))
        .filter((x): x is GraphNode => x !== undefined)
        .map((p): BridgePortView => {
          if (parseNodeId(p.id).kind !== 'AggregateInterface') return { id: p.id, name: nameOf(p), bond: null };
          const lacp = str(p, 'AggregateInterface.lacp_mode');
          return {
            id: p.id,
            name: nameOf(p),
            bond: {
              mode: lacp === 'active' || lacp === 'passive' ? 'lacp' : lacp === 'off' ? 'other' : null,
              members: edgesIn(doc, p.id, 'MemberOfAggregate')
                .map((e) => live(doc, e.from))
                .filter((x): x is GraphNode => x !== undefined)
                .map((m) => ({ id: m.id, name: nameOf(m) }))
                .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true })),
            },
          };
        })
        .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true })),
    }))
    .sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
}

// ---------------------------------------------------------------------------
// Writers

/** An address the schema can hold (`InterfaceAddress` is IPv4 with its prefix); others are left out. */
function addressesOf(list: readonly string[]): string[] {
  const out: string[] = [];
  for (const a of list) {
    try {
      const v = interfaceAddress(a) as string;
      if (!out.includes(v)) out.push(v);
    } catch {
      // An IPv6 address, or one the reader passed that the schema cannot hold.
    }
  }
  return out;
}

function setOrClear(b: Build, id: string, key: string, value: string | number | boolean | string[] | null, current: unknown): void {
  const same = Array.isArray(value) ? Array.isArray(current) && value.join('|') === (current as string[]).join('|') : value === current;
  if (same) return;
  if (value === null || (Array.isArray(value) && value.length === 0)) clearNodeField(b, id, key);
  else setNodeField(b, id, key, value);
}

function guestFields(f: GuestFacts): Record<string, string | number | boolean> {
  const fields: Record<string, string | number | boolean> = {
    'Guest.name': text(f.name) as string,
    'Guest.vmid': uint(f.vmid, 32) as number,
    'Guest.guest_type': token(f.type) as string,
  };
  if (f.state !== null) fields['Guest.state'] = token(f.state) as string;
  if (f.template) fields['Guest.template'] = true;
  return fields;
}

/** A NIC's fields in the schema's spelling; a MAC or tag the schema refuses is left out. */
function nicFields(n: NicFacts): { name: string; mac: string | null; tag: string | null; addresses: string[] } {
  let mac: string | null = null;
  let tag: string | null = null;
  try {
    if (n.mac !== null) mac = macAddress(n.mac) as string;
  } catch {
    mac = null;
  }
  try {
    if (n.tag !== null) tag = vlanId(n.tag) as string;
  } catch {
    tag = null;
  }
  return { name: identifier(n.name) as string, mac, tag, addresses: addressesOf(n.addresses) };
}

function plugIn(b: Build, nicId: string, deviceId: string, bridge: string | null): void {
  const target = bridge !== null ? interfaceNamed(b.doc, deviceId, bridge) : undefined;
  const now = edgesOut(b.doc, nicId, 'VNicOn')[0];
  if (now && now.to === target?.id) return;
  if (now) tombstone(b, new Set(), new Set([now.id]));
  if (target) addEdge(b, 'VNicOn', nicId, target.id);
}

/** Makes the guest's NICs what the reading says: one per name, each plugged into its bridge on
 * `deviceId`. NICs the reading no longer lists go. */
function writeNics(b: Build, guestId: string, deviceId: string, nics: readonly NicFacts[]): void {
  const have = new Map(guestView(b.doc, deviceId, live(b.doc, guestId)!).nics.map((n) => [n.name, n]));
  const wanted = new Set<string>();
  for (const n of nics) {
    const f = nicFields(n);
    wanted.add(f.name);
    const old = have.get(f.name);
    let id: string;
    if (old === undefined) {
      const fields: Record<string, string | string[]> = { 'GuestNic.name': f.name };
      if (f.mac !== null) fields['GuestNic.mac'] = f.mac;
      if (f.tag !== null) fields['GuestNic.vlan_tag'] = f.tag;
      if (f.addresses.length > 0) fields['GuestNic.address'] = f.addresses;
      id = addNode(b, 'GuestNic', fields);
      addEdge(b, 'HasGuestNic', guestId, id);
    } else {
      id = old.id;
      const node = live(b.doc, id)!;
      setOrClear(b, id, 'GuestNic.mac', f.mac, fieldValue(node.fields, 'GuestNic.mac'));
      setOrClear(b, id, 'GuestNic.vlan_tag', f.tag, fieldValue(node.fields, 'GuestNic.vlan_tag'));
      setOrClear(b, id, 'GuestNic.address', f.addresses, fieldValue(node.fields, 'GuestNic.address'));
    }
    plugIn(b, id, deviceId, n.bridge);
  }
  for (const [name, old] of have) {
    if (wanted.has(name)) continue;
    const gone = cascadeRemoval(b.doc, old.id);
    tombstone(b, gone.nodeIds, gone.edgeIds);
  }
}

/** A new guest on `deviceId`, with its NICs. Answers its id. */
export function addGuest(b: Build, deviceId: string, f: GuestFacts): string {
  const id = addNode(b, 'Guest', guestFields(f));
  addEdge(b, 'HasGuest', deviceId, id);
  writeNics(b, id, deviceId, f.nics ?? []);
  return id;
}

/** Brings a guest the design has up to what the reading says, moving it to `deviceId` when it
 * runs on another node now. The guest keeps its id, notes and history. */
export function updateGuest(b: Build, guestId: string, deviceId: string, f: GuestFacts): void {
  const node = live(b.doc, guestId);
  if (!node) throw new RangeError(`${guestId} is not a guest in this design`);
  const owner = edgesIn(b.doc, guestId, 'HasGuest')[0];
  if (owner && owner.from !== deviceId) {
    tombstone(b, new Set(), new Set([owner.id]));
    addEdge(b, 'HasGuest', deviceId, guestId);
  } else if (!owner) {
    addEdge(b, 'HasGuest', deviceId, guestId);
  }
  const want = guestFields(f);
  for (const key of ['Guest.name', 'Guest.vmid', 'Guest.guest_type', 'Guest.state', 'Guest.template']) {
    setOrClear(b, guestId, key, want[key] ?? null, fieldValue(live(b.doc, guestId)!.fields, key) ?? null);
  }
  if (f.nics !== null) writeNics(b, guestId, deviceId, f.nics);
  else {
    // Its config was not read: keep the NICs, plugged into the same-named bridge on its node now.
    for (const nic of guestView(b.doc, deviceId, live(b.doc, guestId)!).nics) plugIn(b, nic.id, deviceId, nic.onName);
  }
}

/** Takes a guest away, with its NICs and their links. */
export function removeGuest(b: Build, guestId: string): void {
  const gone = cascadeRemoval(b.doc, guestId);
  for (const e of edgesIn(b.doc, guestId, 'HasGuest')) gone.edgeIds.add(e.id);
  tombstone(b, gone.nodeIds, gone.edgeIds);
}

/** What a reading says a bridge rides on: a bond (`mode` as Linux names it, and its members) or
 * one interface. */
export interface BridgeFacts {
  name: string;
  vlanAware: boolean;
  ports: readonly { name: string; bond: { mode: string | null; members: readonly string[] } | null }[];
}

function ensureInterface(b: Build, deviceId: string, name: string, form: 'ethernet' | 'bridge'): string {
  const have = interfaceNamed(b.doc, deviceId, name);
  if (have) return have.id;
  const id = addNode(b, 'Interface', { 'Interface.name': interfaceName(name) as string, 'Interface.form': token(form) as string });
  addEdge(b, 'HasInterface', deviceId, id);
  return id;
}

/** Linux's `802.3ad` is LACP, and it speaks first: the kernel's `lacp_active` defaults to on
 * (Documentation/networking/bonding.rst, read 2026-12-11). Every other mode runs no LACP. */
function lacpOf(mode: string | null): 'active' | 'off' | null {
  if (mode === null) return null;
  return mode === '802.3ad' || mode.startsWith('lacp-') ? 'active' : 'off';
}

/** Makes a bridge, and what it rides on, what the reading says. Answers the bridge's id. */
export function writeBridge(b: Build, deviceId: string, f: BridgeFacts): string {
  const id = ensureInterface(b, deviceId, f.name, 'bridge');
  const node = live(b.doc, id)!;
  if (str(node, 'Interface.form') !== 'bridge') setNodeField(b, id, 'Interface.form', token('bridge'));
  setOrClear(b, id, 'Interface.vlan_aware', f.vlanAware ? true : null, fieldValue(live(b.doc, id)!.fields, 'Interface.vlan_aware') ?? null);
  const wanted = new Set<string>();
  for (const p of f.ports) {
    let portId: string;
    if (p.bond !== null) {
      const have = interfaceNamed(b.doc, deviceId, p.name);
      if (have && parseNodeId(have.id).kind === 'AggregateInterface') portId = have.id;
      else {
        const fields: Record<string, string> = { 'AggregateInterface.name': interfaceName(p.name) as string };
        const lacp = lacpOf(p.bond.mode);
        if (lacp !== null) fields['AggregateInterface.lacp_mode'] = lacp;
        portId = addNode(b, 'AggregateInterface', fields);
        addEdge(b, 'HasInterface', deviceId, portId);
      }
      const lacp = lacpOf(p.bond.mode);
      if (lacp !== null) setOrClear(b, portId, 'AggregateInterface.lacp_mode', lacp, fieldValue(live(b.doc, portId)!.fields, 'AggregateInterface.lacp_mode') ?? null);
      for (const m of p.bond.members) {
        const member = ensureInterface(b, deviceId, m, 'ethernet');
        if (parseNodeId(member).kind !== 'Interface') continue;
        const on = edgesOut(b.doc, member, 'MemberOfAggregate')[0];
        if (on?.to === portId) continue;
        if (on) tombstone(b, new Set(), new Set([on.id]));
        addEdge(b, 'MemberOfAggregate', member, portId);
      }
    } else {
      portId = ensureInterface(b, deviceId, p.name, 'ethernet');
    }
    wanted.add(portId);
    const rides = edgesOut(b.doc, portId, 'BridgePort')[0];
    if (rides?.to === id) continue;
    if (rides) tombstone(b, new Set(), new Set([rides.id]));
    addEdge(b, 'BridgePort', portId, id);
  }
  for (const e of edgesIn(b.doc, id, 'BridgePort')) if (!wanted.has(e.from)) tombstone(b, new Set(), new Set([e.id]));
  return id;
}
