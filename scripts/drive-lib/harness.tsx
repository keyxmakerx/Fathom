// Test harness for the drawing drives, copied into client/src/ under this run's name (`run.mjs`)
// only while a drive runs. Mounts the real App signed in, with fetch answered
// here; the redaction gate is the real wasm, never reimplemented.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

import './index.css';
import App from './App';
import { Hints } from './components/shell/Hints';
import { drawOnScreen } from './components/drawing/virtualise';
import { concatBytes, lp, u64LE } from './crypto/bytes';
import { generateKeyPair } from './crypto/keys';
import { readPlain, SCHEMA_VERSION, writePlain } from './document/plain';
import { viewOf } from './document/view';
import { newUlid } from './document/ulid';
import { notesOf } from './document/notes';
import { fittedMissing } from './document/stock';
import { Engine } from './engine/engine';
// The tree's dictionaries stand in for `GET /engines/dictionaries` (ADR-0044 Phase 5): what a new
// server serves. This file is copied into the client only while a drive runs.
import { treeDictionaries } from './engine/treeDictionaries';
import { Mirror } from './engine/mirror';
import { setSession } from './state/sessionState';
import {
  catalogueFrom,
  seedCanvasScene,
  seedSuggestScene,
  seedHostsScene,
  seedDockerPasteScene,
  seedFolderScene,
  seedLookScene,
  seedWorkScene,
  seedShipmentsScene,
  seedDocsScene,
  seedCableGroupsScene,
  seedCableGroupsSpeedScene,
  seedShowScene,
  seedRoutingScene,
  seedPowerScene,
  seedLbScene,
  seedLinksScene,
  seedByNetworkScene,
  seedStripScene,
  seedRoutingVrfScene,
  seedRoutingNatScene,
  seedBesideChange,
  seedConflictingChange,
  seedLongHistory,
  seedUnnamedDevices,
  seedConnectedDevices,
  seedDockerScene,
  seedEmptyDesign,
  seedFreestanding,
  seedFacesScene,
  seedBenchScene,
  seedFirmwareScene,
  seedSpareFirmwareScene,
  COST_CENTRE,
  seedInventoryScene,
  seedIpamScene,
  seedHistoryVersions,
  seedManyDevicesScene,
  seedNetworksScene,
  seedPrintAttackScene,
  seedPrintLoftScene,
  seedPrintScene,
  seedShelfScene,
  seedShelfRoomScene,
  seedShelfCableScene,
  seedShelfFarScene,
  seedSweetchScene,
  seedSweetchCrossScene,
  seedBulkEstate,
  seedSingleDevice,
  seedTagsScene,
  seedSpotUnknownScene,
  seedUnplacedDevice,
  seedVerifyScene,
} from './drive-seed';
import { buildSample, sample } from './components/home/sampleNetwork';

const ORG_ID = 'org-drive';
const SCOPE_ID = 'scope-drive';
const DESIGN_ID = 'design-drive';
/** GitHub issue #54's own drive — "open a second design: it has its own
 * list." Every other scene still opens exactly one design (`DESIGN_ID`
 * alone); this one is seeded too only when `scene === 'cable-groups'`,
 * below. */
const DESIGN_ID_2 = 'design-drive-2';
/** The signed-in account this harness installs — every seeded batch below
 * is stamped with this same id, so `document/undo.ts`'s `undoable` finds
 * them as "mine". A real ulid, not a readable string: the wasm engine
 * parses every provenance `assertedBy` as one (`Id(Ulid(...))`) the moment a
 * chassis is selected and the document is loaded into it. */
const ME = (() => {
  // Kept for the tab, so a page reload is the same person (what is remembered per account in the browser holds).
  try {
    const kept = sessionStorage.getItem('drive-me');
    if (kept != null) return kept;
    const made = newUlid();
    sessionStorage.setItem('drive-me', made);
    return made;
  } catch {
    return newUlid();
  }
})();
/** ADR-0053 §3's "you undo your own changes": a second, real account whose
 * own batch can conflict with one of mine — also a real ulid, for the same
 * reason. */
const COLLEAGUE = newUlid();

// Bytes to latin1, built in a loop — never `String.fromCharCode(...bytes)`
// with a spread, which overflows the call stack on a real document's byte
// length and would show up here as a fake save conflict.
function bytesToLatin1(bytes: Uint8Array): string {
  let s = '';
  for (let i = 0; i < bytes.length; i += 1) s += String.fromCharCode(bytes[i]);
  return s;
}

/** The overview scene's folders: HQ (where the open design's closet is), DC-1 and POP-North are hubs, Branch-Leeds a
 * branch; eleven customer sites, nine served by POP-North by hand, two by HQ through their links. The person is a
 * steward of HQ and DC-1 only: elsewhere a move lasts until they leave. */
type OverviewScope = { scope_id: string; parent_scope_id: string | null; kind: string; display_name: string; depth: number; path: string; capability: string; place_form?: string; place_role?: string; map_at?: [number, number] | null; served_by?: string | null };
const overviewScopes: OverviewScope[] = [
  { scope_id: 'site-hq', parent_scope_id: null, kind: 'network', display_name: 'HQ', depth: 0, path: 'hq', capability: 'steward', place_form: 'central_office', place_role: 'hub' },
  { scope_id: 'bld-hq', parent_scope_id: 'site-hq', kind: 'building', display_name: 'HQ tower', depth: 1, path: 'hq.t', capability: 'steward' },
  { scope_id: SCOPE_ID, parent_scope_id: 'bld-hq', kind: 'rack', display_name: 'MDF', depth: 2, path: 'hq.t.mdf', capability: 'steward' },
  { scope_id: 'site-dc1', parent_scope_id: null, kind: 'network', display_name: 'DC-1', depth: 0, path: 'dc1', capability: 'steward', place_form: 'data_centre', place_role: 'hub' },
  { scope_id: 'site-pop', parent_scope_id: null, kind: 'network', display_name: 'POP-North', depth: 0, path: 'pop', capability: 'read', place_form: 'headend', place_role: 'hub' },
  { scope_id: 'site-leeds', parent_scope_id: null, kind: 'network', display_name: 'Branch-Leeds', depth: 0, path: 'leeds', capability: 'read', place_form: 'central_office', place_role: 'branch' },
  ...['Acme Bakery', 'Bluebell Dental', 'Corner Books', 'Dovetail Joinery', 'Elm Street Vets', 'Fernhill School', 'Granary Cafe', 'Harbour Lofts', 'Ivy Florists'].map((name, i) => ({ scope_id: `cust-${i}`, parent_scope_id: null, kind: 'network', display_name: name, depth: 0, path: `c${i}`, capability: 'read', place_role: 'customer', served_by: 'site-pop' })),
  ...['Juniper Gym', 'Kestrel Print'].map((name, i) => ({ scope_id: `cust-hq-${i}`, parent_scope_id: null, kind: 'network', display_name: name, depth: 0, path: `ch${i}`, capability: 'read', place_role: 'customer' })),
];
const overviewDesigns: [string, string, string][] = [
  ['design-dc1', 'site-dc1', 'DC-1 core'],
  ['design-pop', 'site-pop', 'POP-North'],
  ['design-leeds', 'site-leeds', 'Branch-Leeds'],
  ['design-acme', 'cust-0', 'Acme Bakery'],
  ['design-juniper', 'cust-hq-0', 'Juniper Gym'],
  ['design-kestrel', 'cust-hq-1', 'Kestrel Print'],
];
function overviewPoint(design: string, designName: string, element: string, port: string, device: string, meets: string, extra: Record<string, unknown> = {}) {
  return { design, designName, element, kind: 'connection', open: element, name: port, model: '', serial: '', device, place: '', addresses: [], point: { meets, circuit: '', carrier: '', their: '', ...((extra.point as object) ?? {}) }, ...Object.fromEntries(Object.entries(extra).filter(([k]) => k !== 'point')) };
}
function overviewLink(a: [string, string, string, string, string], b: [string, string, string, string, string], meets: string, circuit: string, carrier: string) {
  const end = (x: typeof a, y: typeof a) => overviewPoint(x[0], x[1], x[2], x[3], x[4], meets, { point: { circuit, carrier, their: `${y[4]} · ${y[3]}`, farDesign: y[0], farElement: y[2] }, farDesignName: y[1], farDevice: y[4], farPort: y[3] });
  return [end(a, b), end(b, a)];
}
const overviewPoints = [
  ...overviewLink([DESIGN_ID, 'HQ core', 'physical-port:hq-1', 'xe-0/0/1', 'rtr-edge-1'], ['design-dc1', 'DC-1 core', 'physical-port:dc-1', 'Et1', 'core-1'], 'carrier_circuit', 'NW-4471', 'FibreCo'),
  ...overviewLink([DESIGN_ID, 'HQ core', 'physical-port:hq-2', 'xe-0/0/2', 'rtr-edge-1'], ['design-dc1', 'DC-1 core', 'physical-port:dc-2', 'Et2', 'core-1'], 'carrier_circuit', 'NW-4472', 'FibreCo'),
  ...overviewLink(['design-dc1', 'DC-1 core', 'physical-port:dc-3', 'Et3', 'core-1'], ['design-pop', 'POP-North', 'physical-port:pop-1', 'xe-1/0/0', 'olt-2'], 'cross_connect', 'XC-88213', 'dark fibre'),
  ...overviewLink(['design-dc1', 'DC-1 core', 'physical-port:dc-4', 'Et12', 'core-1'], ['design-leeds', 'Branch-Leeds', 'physical-port:leeds-1', 'wan0', 'fw-leeds'], 'our_sites', 'MPLS-221', 'MPLS'),
  ...overviewLink(['design-pop', 'POP-North', 'physical-port:pop-2', 'PON 1/4', 'olt-2'], ['design-acme', 'Acme Bakery', 'physical-port:acme-1', 'ont-0193', 'ont'], 'customer_handoff', 'CUST-0193', ''),
  ...overviewLink([DESIGN_ID, 'HQ core', 'physical-port:hq-3', 'ge-0/0/5', 'rtr-edge-1'], ['design-juniper', 'Juniper Gym', 'physical-port:jun-1', 'wan', 'cpe'], 'customer_handoff', 'CUST-0201', ''),
  ...overviewLink([DESIGN_ID, 'HQ core', 'physical-port:hq-4', 'ge-0/0/6', 'rtr-edge-1'], ['design-kestrel', 'Kestrel Print', 'physical-port:kes-1', 'wan', 'cpe'], 'customer_handoff', 'CUST-0202', ''),
  // A splice with no far design, and a handoff into a design this person cannot read: only its name shows.
  overviewPoint('design-pop', 'POP-North', 'physical-port:pop-9', 'splice tray 3, fibre 7', 'splice-1', 'splice', { point: { their: 'Street cabinet 14' } }),
  overviewPoint('design-pop', 'POP-North', 'physical-port:pop-10', 'PON 2/1', 'olt-2', 'customer_handoff', { point: { circuit: 'CUST-0377', their: 'Lantern Studio', farDesign: 'design-closed', farElement: 'physical-port:closed-1' } }),
];
function overviewAnswer(p: string, method: string, requestBody: Uint8Array): Response | null {
  const org = `/organisations/${ORG_ID}`;
  if (method === 'GET' && p === `${org}/scopes`) return json(overviewScopes);
  if (method === 'POST' && p === `${org}/estate/connections`) return json({ hits: overviewPoints, designs: overviewDesigns.length + 1, behind: 0, more: false });
  const m = /^\/organisations\/[^/]+\/scopes\/([^/]+)\/overview$/.exec(p);
  if (method === 'POST' && m) {
    const scope = overviewScopes.find((x) => x.scope_id === decodeURIComponent(m[1]));
    if (scope == null) return new Response('no such folder\n', { status: 404 });
    if (scope.capability !== 'steward') return new Response('only a steward of the folder may do that\n', { status: 403 });
    const sent = JSON.parse(new TextDecoder().decode(requestBody)) as { at?: [number, number] | null; servedBy?: string | null };
    if (sent.at !== undefined) scope.map_at = sent.at;
    if (sent.servedBy !== undefined) scope.served_by = sent.servedBy;
    window.__overviewSaves__ = (window.__overviewSaves__ ?? 0) + 1;
    return json(scope);
  }
  return null;
}

function json(value: unknown, status = 200): Response {
  return new Response(JSON.stringify(value), { status });
}

async function bodyBytes(init?: RequestInit): Promise<Uint8Array> {
  const body = init?.body;
  if (body == null) return new Uint8Array(0);
  if (body instanceof Uint8Array) return body;
  if (body instanceof ArrayBuffer) return new Uint8Array(body);
  return new Uint8Array(await new Response(body as BodyInit).arrayBuffer());
}

function schemaMinor(): number {
  const m = /^0\.(\d+)$/.exec(SCHEMA_VERSION);
  if (!m) throw new Error(`SCHEMA_VERSION "${SCHEMA_VERSION}" is not "0.<minor>"`);
  return Number.parseInt(m[1], 10);
}

interface RecordedRequest {
  method: string;
  url: string;
  bodyLatin1: string;
}

declare global {
  interface Window {
    __requests__: RecordedRequest[];
    /** The two real ulids `ME`/`COLLEAGUE` above, so a driving script can
     * assert against the colleague's actual id without guessing one. */
    __driveActors__: { me: string; colleague: string };
    /** Every payload this mocked backend "saves" (the `POST .../versions`
     * handler below) is also loaded through the real engine, right here, the
     * moment it lands — so a document the server would actually refuse can
     * never hide behind a mock that accepted it. Empty when every save this
     * scene made was loadable; a driving script asserts on that after each
     * scene. */
    __saveLoadFailures__: string[];
    /** "Assert each scene saved at least once" — every successful
     * `POST .../versions` this scene's mocked backend answered, so a driving
     * script can tell a scene that never wrote anything apart from one whose
     * writes all happened to load fine. */
    __saveCount__: number;
    __overviewSaves__?: number;
    /** Every body this backend stored as a doc file, as Latin-1 text. */
    __uploads__: string[];
    __deleted__: string[];
    /** The `positionU` the last saved document gives the chassis with this hostname. */
    __savedPositionU__: (hostname: string) => number | null;
    /** The cable ids of the scene, when it was opened with corrections=1. */
    __cableIds__: string[];
    /** The Verify scene's node ids, by name (r1, r2, a, b, c, shelf, store, optic), and the counts this mocked backend holds. */
    __verifyIds__?: Record<string, string>;
    __counts__?: Array<Record<string, unknown>>;
    /** The note texts on a device, rack or stock item as the last save holds them, and how many undo steps that save holds. */
    __savedNotes__?: (name: string) => string[];
    __savedBatches__?: () => number;
    /** Every fitted thing the last save marks not found, as "<name> <day>" (ADR-0110). */
    __savedMissing__?: () => string[];
    /** A drive sets this to make every count request fail the way a phone with no signal does. */
    __noSignal__?: boolean;
    /** A drive sets this to make every save answer 503, to prove what the client does then. */
    __failSaves__?: boolean;
    /** The organisation's tag list (sign-off d86) `GET .../tags` answers; empty when unset. */
    __orgTags__?: { id: string; name: string; meaning: string | null; createdBy: string; was: string[] }[];
    /** d62: versions saved from now on were drawn by someone else, so the drive's Steward may sign them. */
    __drawnByOther__?: boolean;
    /** The design's AI ideas, as the server lists them (ADR-0072); none unless a script sets some. */
    __aiIdeas__?: unknown[];
  }
}

/** The canvas scene with a Junos config pasted into fw-01: two addressed units in two zones, a static route
 * and one policy that names an application, so a trace from fw-01 has a route hop and a firewall hop to show. */
const TRACE_CONFIG = `set interfaces ge-0/0/0 unit 0 family inet address 203.0.113.2/30
set interfaces ge-0/0/1 unit 0 family inet address 10.0.0.1/24
set routing-options static route 198.51.100.0/24 next-hop 203.0.113.1
set security zones security-zone trust interfaces ge-0/0/1.0
set security zones security-zone untrust interfaces ge-0/0/0.0
set security policies from-zone trust to-zone untrust policy block-smb match source-address any
set security policies from-zone trust to-zone untrust policy block-smb match destination-address any
set security policies from-zone trust to-zone untrust policy block-smb match application junos-smb
set security policies from-zone trust to-zone untrust policy block-smb then deny
set security policies from-zone trust to-zone untrust policy allow-web match source-address any
set security policies from-zone trust to-zone untrust policy allow-web match destination-address any
set security policies from-zone trust to-zone untrust policy allow-web match application junos-https
set security policies from-zone trust to-zone untrust policy allow-web then permit
`;
async function seedTraceScene(catalogue: ReturnType<typeof catalogueFrom>) {
  const base = seedCanvasScene(catalogue, ME);
  const fw = viewOf(base, catalogue).racks.flatMap((r) => r.chassis).find((c) => c.hostname === 'fw-01')!;
  const mirror = new Mirror(await Engine.init(undefined, treeDictionaries()));
  mirror.load(base);
  return mirror.pasteInto(fw.deviceId, TRACE_CONFIG).doc;
}

async function main() {
  window.__driveActors__ = { me: ME, colleague: COLLEAGUE };
  const params = new URLSearchParams(window.location.search);
  const scene = params.get('scene') ?? 'empty';
  // `onScreenFrom`: how many nodes before the canvas draws only what is on screen (drive-estate.mjs draws all).
  if (params.get('onScreenFrom') != null) drawOnScreen.from = Number(params.get('onScreenFrom'));
  const capability = params.get('capability') === 'read' ? 'read' : 'steward';

  const cat = await (await fetch('/drive-catalogue.json')).json();
  const catalogue = catalogueFrom(cat);

  let doc;
  if (scene === 'trail') doc = seedConnectedDevices(catalogue, ME);
  else if (scene === 'canvas') doc = seedCanvasScene(catalogue, ME);
  else if (scene === 'suggest') doc = seedSuggestScene(ME);
  else if (scene === 'hosts') doc = seedHostsScene(ME);
  else if (scene === 'docker-paste') doc = seedDockerPasteScene(ME);
  else if (scene === 'folder') doc = seedFolderScene(ME);
  else if (scene === 'look') doc = seedLookScene(catalogue, ME);
  else if (scene === 'work') doc = seedWorkScene(catalogue, ME, COLLEAGUE);
  else if (scene === 'shipments') doc = seedShipmentsScene(catalogue, ME);
  else if (scene === 'docs') doc = seedDocsScene(catalogue, ME, COLLEAGUE);
  else if (scene === 'show') doc = seedShowScene(catalogue, ME);
  else if (scene === 'routing') doc = seedRoutingScene(catalogue, ME);
  else if (scene === 'power') doc = seedPowerScene(catalogue, ME);
  else if (scene === 'lb') doc = seedLbScene(catalogue, ME);
  else if (scene === 'bench') doc = seedBenchScene(catalogue, ME);
  else if (scene === 'links') doc = seedLinksScene(catalogue, ME);
  else if (scene === 'by-network') doc = seedByNetworkScene(catalogue, ME);
  else if (scene === 'overview') doc = seedLinksScene(catalogue, ME);
  else if (scene === 'strip') doc = seedStripScene(catalogue, ME);
  else if (scene === 'routing-vrf') doc = seedRoutingVrfScene(catalogue, ME);
  else if (scene === 'routing-nat') doc = seedRoutingNatScene(catalogue, ME);
  else if (scene === 'conflict') doc = seedConflictingChange(catalogue, ME, COLLEAGUE);
  else if (scene === 'unnamed') doc = seedUnnamedDevices(catalogue, ME);
  else if (scene === 'long') doc = seedLongHistory(catalogue, ME);
  else if (scene === 'beside') doc = seedBesideChange(catalogue, ME, COLLEAGUE);
  else if (scene === 'note' || scene === 'typed') doc = seedSingleDevice(catalogue, ME);
  else if (scene === 'freestanding') doc = seedFreestanding(catalogue, ME);
  else if (scene === 'faces') doc = seedFacesScene(catalogue, ME);
  else if (scene === 'firmware') doc = seedFirmwareScene(catalogue, ME);
  else if (scene === 'spare-firmware') doc = seedSpareFirmwareScene(catalogue, ME);
  else if (scene === 'networks' || scene === 'networks-010') doc = seedNetworksScene(catalogue, ME);
  else if (scene === 'tags') doc = seedTagsScene(catalogue, ME);
  else if (scene === 'spot-unknown') doc = seedSpotUnknownScene(catalogue, ME);
  else if (scene === 'inventory') doc = seedInventoryScene(catalogue, ME);
  // The full-screen relational filter (d48): the home lab sample, with its VLANs, addresses and two switches.
  else if (scene === 'relate') doc = buildSample(sample('home-lab'), new Map()).doc;
  else if (scene === 'ipam') doc = seedIpamScene(catalogue, ME);
  else if (scene === 'docker') doc = seedDockerScene(catalogue, ME);
  else if (scene === 'unplaced') doc = seedUnplacedDevice(ME);
  else if (scene === 'print') doc = seedPrintScene(catalogue, ME);
  else if (scene === 'print-attack') doc = seedPrintAttackScene(catalogue, ME);
  else if (scene === 'print-loft') doc = seedPrintLoftScene(catalogue, ME);
  else if (scene === 'node-identity') doc = seedManyDevicesScene(catalogue, ME);
  else if (scene === 'shelf') doc = seedShelfScene(catalogue, ME);
  else if (scene === 'shelf-room') doc = seedShelfRoomScene(catalogue, ME);
  else if (scene === 'shelf-room-far') doc = seedShelfFarScene(catalogue, ME);
  else if (scene === 'shelf-cable') doc = seedShelfCableScene(catalogue, ME);
  else if (scene === 'sweetch') doc = seedSweetchScene(catalogue, ME);
  else if (scene === 'sweetch-cross') doc = seedSweetchCrossScene(catalogue, ME);
  else if (scene === 'trace') doc = await seedTraceScene(catalogue);
  else if (scene === 'verify') doc = seedVerifyScene(ME);
  else if (scene === 'estate') doc = seedBulkEstate(ME, 0.15);
  else if (scene === 'scale') doc = seedBulkEstate(ME, Number(params.get('scale') ?? '1'), params.get('sites')?.split(','));
  else if (scene === 'cable-groups') doc = seedCableGroupsScene(catalogue, ME);
  else if (scene === 'cable-groups-speed') doc = seedCableGroupsSpeedScene(catalogue, ME, Number(params.get('count') ?? '2100'));
  else doc = seedEmptyDesign();

  const faceplateTemplates: Array<{ id: string; name: string; role: string | null; ports: unknown[]; createdBy: string }> = [];
  // Shared Inventory views (INV-1, migration 0105): one a colleague shared, which this person may open but not change.
  type MockView = { id: string; name: string; kind: string; q: string; sorts: Array<{ key: string; dir: string }>; createdBy: string; design?: string };
  const sharedViews: MockView[] = [{ id: '01JVIEW0000000000000000001', name: 'Servers', kind: 'devices', q: 'role:server', sorts: [], createdBy: COLLEAGUE }];
  const viewJson = (v: MockView) => ({ ...v, mayChange: v.createdBy === ME });
  const drawnModels: Array<{ id: string; version: number; createdBy: string; createdAt: number; drawing: unknown; signedBy: string | null }> = [];
  // Every saved version of DESIGN_ID, for the History panel: `log[v - 1]`.
  const nowUnix = Math.floor(Date.now() / 1000);
  const log: { bytes: Uint8Array; atUnix: number; actor: string }[] = [];
  if (scene === 'history') {
    const docs = seedHistoryVersions(catalogue, ME, COLLEAGUE);
    docs.forEach((d, i) => log.push({ bytes: writePlain(d), atUnix: nowUnix - (docs.length - i) * 3600, actor: i === 1 ? COLLEAGUE : ME }));
    doc = docs[docs.length - 1]!;
  }
  let bytes = writePlain(doc);
  if (log.length === 0) log.push({ bytes, atUnix: nowUnix, actor: ME });
  // ADR-0058's drive check: "open a 0.10 design" — the header alone is
  // downgraded (decision 6 is additive, and ACCEPTED_OLDER_SCHEMA_VERSIONS
  // accumulates rather than replaces, so a 0.10 declaration over this
  // scene's nodes is still legal at 0.14), the same substitution
  // `plain.test.ts`'s "opens a 0.10 vector" tests make.
  if (scene === 'networks-010') {
    const text = new TextDecoder().decode(bytes);
    const downgraded = text.replace(`schema ${SCHEMA_VERSION}`, 'schema 0.10');
    if (downgraded === text) throw new Error('networks-010: the schema-version substitution did not land');
    bytes = new TextEncoder().encode(downgraded);
  }
  const minor = schemaMinor();

  // GitHub issue #54's own drive: a second, wholly separate design —
  // `fathom.cables.<designId>` (`cableGroups.ts`) is per design, so a second
  // one must open with no list of its own. Every other scene keeps carrying
  // exactly the one entry every earlier version of this harness held as
  // plain `version`/`bytes` locals; `designs` below is that same pair,
  // generalised to a map so the two id-addressed routes further down can
  // serve either design by id rather than only ever `DESIGN_ID`.
  const designs = new Map<string, { version: number; bytes: Uint8Array; name?: string }>();
  // `home`: no design yet, so Home stays up (r15-start's sample card and first steps) instead of landing in one.
  if (scene !== 'home') designs.set(DESIGN_ID, { version: log.length, bytes });
  if (scene === 'cable-groups') {
    designs.set(DESIGN_ID_2, { version: 1, bytes: writePlain(seedEmptyDesign()) });
  }

  // Boot the real engine once, so every mocked save below can be checked
  // against it — the same `engine.loadPlain` the lead's "a design stays
  // saveable after undo" proof calls, just run here for every scene rather
  // than one test.
  window.__saveLoadFailures__ = [];
  window.__saveCount__ = 0;
  window.__uploads__ = [];
  window.__deleted__ = [];
  const driveFiles: Record<string, Uint8Array> = {};
  let verifyEngine: Engine | null = null;
  try {
    verifyEngine = await Engine.init(undefined, treeDictionaries());
  } catch (e) {
    window.__saveLoadFailures__.push(`the verifying engine itself failed to boot: ${e instanceof Error ? e.message : String(e)}`);
  }

  window.__savedPositionU__ = (hostname) => {
    const saved = viewOf(readPlain(designs.get(DESIGN_ID)!.bytes), catalogue);
    return saved.racks.flatMap((r) => r.chassis).find((c) => c.hostname === hostname)?.positionU ?? null;
  };

  // The notes on a device (by hostname), a rack (by label) or a stock item (by name), as the last save holds them.
  window.__savedNotes__ = (name) => {
    const saved = readPlain(designs.get(DESIGN_ID)!.bytes);
    const v = viewOf(saved, catalogue);
    const deviceId = saved.nodes.find((n) => n.id.startsWith('device:') && n.fields['Device.hostname']?.value === name)?.id;
    const rackId = v.racks.find((r) => r.label === name)?.id;
    const owner = deviceId ?? rackId;
    return owner ? notesOf(saved, owner).map((n) => n.text) : [];
  };
  window.__savedBatches__ = () => readPlain(designs.get(DESIGN_ID)!.bytes).batches.length;
  window.__savedMissing__ = () => fittedMissing(readPlain(designs.get(DESIGN_ID)!.bytes)).map((f) => `${f.title} ${f.since}`);

  const fieldDefs: Array<Record<string, unknown> & { id: string; version: number; archived: boolean }> =
    scene === 'inventory' ? [{ id: COST_CENTRE.id, kind: 'device', name: 'Cost centre', type: 'text', choices: [], version: 1, createdBy: ME, archived: false }] : [];
  // Cable corrections from the floor (the server's `corrections.rs`, in miniature): a Draw reader
  // lists everything, a Read reader only their own; only Draw decides; a second decision is a 409.
  type MockCorrection = Record<string, unknown> & { id: string; sender: string; state: string; version: number };
  const corrections: MockCorrection[] = [];
  if (params.get('corrections') === '1') {
    const cableIds = viewOf(doc, catalogue).cables.map((c) => c.id);
    const mk = (n: number, sender: string, senderName: string, cable: string, kind: string, text: string, state = 'open'): MockCorrection => ({
      id: `01JCORRECTION0000000000000${n}`, designId: DESIGN_ID, cable, kind, text, sender, senderName,
      createdAt: Date.UTC(2026, 9, 3, 9, 15 + n), state, decidedBy: state === 'open' ? null : COLLEAGUE,
      decidedAt: state === 'open' ? null : Date.UTC(2026, 9, 3, 10, 0), version: state === 'open' ? 1 : 2,
    });
    corrections.push(
      mk(1, COLLEAGUE, 'Ann Floor', cableIds[0]!, 'label', 'PP1-04'),
      mk(2, COLLEAGUE, 'Ann Floor', cableIds[0]!, 'traced', ''),
      mk(3, COLLEAGUE, 'Ben Rack', cableIds[1]!, 'not_here', 'Behind the blanking plate in B3'),
      mk(4, ME, 'Drive User', cableIds[0]!, 'not_here', '', 'dismissed'),
      // A correction about a cable that is no longer in the design.
      mk(5, COLLEAGUE, 'Ben Rack', `cable:${newUlid()}`, 'label', 'GONE-1'),
    );
    window.__cableIds__ = cableIds;
  }
  // Verify counts (the server's `counts.rs`, in miniature): a Draw reader lists every open and finished count, a Read
  // reader only their own; Read may start, scan and finish their own; only Draw decides; a stale version is a 409.
  type MockScan = { id: string; countId: string; bucket: string; node: string | null; read: string; scannedBy: string; scannedByName: string; createdAt: number };
  type MockCount = Record<string, unknown> & { id: string; startedBy: string; state: string; version: number; scans: MockScan[] };
  const counts: MockCount[] = [];
  window.__counts__ = counts;
  if (scene === 'verify') {
    const v = viewOf(doc, catalogue);
    const ids: Record<string, string> = {};
    for (const r of v.racks) ids[r.label.toLowerCase()] = r.id;
    for (const r of v.racks) for (const c of r.chassis) ids[c.hostname.replace('sw-', '').replace('fw-', '')] = c.id;
    ids.shelf = doc.nodes.find((n) => n.id.startsWith('passive-node:'))!.id;
    ids.store = doc.nodes.find((n) => n.id.startsWith('store:'))!.id;
    ids.optic = doc.nodes.find((n) => n.id.startsWith('stock-item:'))!.id;
    ids.premises = v.premisesId;
    window.__verifyIds__ = ids;
  }
  const countJson = (c: MockCount, withScans: boolean) => {
    const { scans, ...rest } = c;
    return { ...rest, startedByName: c.startedBy === ME ? 'Drive User' : 'Ann Floor', scanCount: scans.length, ...(withScans ? { scans } : {}) };
  };
  window.__requests__ = [];
  const realFetch = window.fetch.bind(window);
  window.fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : (input as Request).url;
    const method = (init?.method ?? (input instanceof Request ? input.method : 'GET')).toUpperCase();
    const requestBody = await bodyBytes(init);
    window.__requests__.push({ method, url, bodyLatin1: bytesToLatin1(requestBody) });

    const u = new URL(url, location.origin);
    const p = u.pathname;
    const org = `/organisations/${ORG_ID}`;

    if (method === 'POST' && p === '/session/nonce') {
      // LP(nonce) || u64(issued_counter), the answer the client reads (ADR-0057 decision 4).
      const nonce = lp(crypto.getRandomValues(new Uint8Array(16)));
      return new Response(concatBytes(nonce, u64LE(0)) as BodyInit, { status: 200 });
    }
    if (method === 'GET' && p === '/setup/state') {
      return new Response(lp(new TextEncoder().encode('done')) as BodyInit, { status: 200 });
    }
    if (method === 'GET' && p === '/placement/flag') {
      return new Response(lp(new TextEncoder().encode('no')) as BodyInit, { status: 200 });
    }
    // The work fields (a plan's Fathom number, who can be assigned, its team) ask for these; empty answers keep their
    // "Could not get ..." alerts off the page, so a drive that counts alerts counts only its own.
    if (method === 'POST' && p.startsWith(`${org}/designs/`) && p.endsWith('/work')) {
      // INV-2's scene names the colleague its fw-01 upgrade is assigned to.
      return json({ numbers: {}, people: scene === 'docs' ? { [COLLEAGUE]: 'Sam Rivera', [ME]: 'Key Maker' } : scene === 'work' ? { [COLLEAGUE]: 'Sam Rivera' } : {} });
    }
    // The organisation's tag list (migration 0160, sign-off d86): Add tag offers it first.
    if (p === `${org}/tags` && method === 'GET') return json(window.__orgTags__ ?? []);
    // Faceplate templates ("Your models") live on the server, one list for the organisation (migration 0076).
    if (p === `${org}/faceplate-templates` && method === 'GET') return json(faceplateTemplates);
    if (p === `${org}/faceplate-templates` && method === 'POST') {
      const sent = JSON.parse(new TextDecoder().decode(requestBody)) as { name: string; role?: string; ports: unknown[]; replaces?: string };
      for (let i = faceplateTemplates.length - 1; i >= 0; i -= 1) if (faceplateTemplates[i].id === sent.replaces) faceplateTemplates.splice(i, 1);
      const made = { id: `01JTEMPLATE${String(faceplateTemplates.length + 1).padStart(15, '0')}`, name: sent.name, role: sent.role ?? null, ports: sent.ports, createdBy: ME };
      faceplateTemplates.push(made);
      return json(made);
    }
    if (p.startsWith(`${org}/faceplate-templates/`) && method === 'DELETE') {
      const id = decodeURIComponent(p.slice(`${org}/faceplate-templates/`.length));
      for (let i = faceplateTemplates.length - 1; i >= 0; i -= 1) if (faceplateTemplates[i].id === id) faceplateTemplates.splice(i, 1);
      return new Response(null, { status: 204 });
    }
    // A view shared with one design (d48): listed only on that design, as the server's 0200 rows are.
    const designViews = p.match(new RegExp(`^${org}/designs/([^/]+)/shared-views$`));
    if (p === `${org}/shared-views` && method === 'GET') return json(sharedViews.filter((v) => !v.design).map(viewJson));
    if (designViews && method === 'GET') return json(sharedViews.filter((v) => v.design === decodeURIComponent(designViews[1]!)).map(viewJson));
    if ((p === `${org}/shared-views` || designViews) && method === 'POST') {
      const sent = JSON.parse(new TextDecoder().decode(requestBody)) as Omit<MockView, 'id' | 'createdBy'>;
      const made: MockView = { id: `01JVIEW${String(Date.now()).padStart(19, '0')}`, name: sent.name, kind: sent.kind, q: sent.q ?? '', sorts: sent.sorts ?? [], createdBy: ME, ...(designViews ? { design: decodeURIComponent(designViews[1]!) } : {}) };
      sharedViews.push(made);
      return json(viewJson(made));
    }
    if (p.startsWith(`${org}/shared-views/`)) {
      const [id, act] = p.slice(`${org}/shared-views/`.length).split('/').map(decodeURIComponent);
      const at = sharedViews.findIndex((v) => v.id === id);
      if (at < 0) return new Response('no such shared view\n', { status: 404 });
      if (sharedViews[at]!.createdBy !== ME) return new Response('not authorised\n', { status: 403 });
      if (method === 'DELETE') {
        sharedViews.splice(at, 1);
        return new Response(null, { status: 204 });
      }
      if (method === 'POST' && act === 'rename') {
        const sent = JSON.parse(new TextDecoder().decode(requestBody)) as { name: string };
        const next = { ...sharedViews[at]!, id: `01JVIEW${String(Date.now()).padStart(19, '0')}`, name: sent.name };
        sharedViews.splice(at, 1, next);
        return json(viewJson(next));
      }
    }
    // d62: the organisation's drawn models (migration 0240), every version kept, the caller a Steward.
    if (p === `${org}/drawn-models` && method === 'GET') return json({ steward: true, versions: drawnModels });
    if (p === `${org}/drawn-models` && method === 'POST') {
      const sent = JSON.parse(new TextDecoder().decode(requestBody)) as { drawing: unknown; model?: string; base?: number };
      const id = sent.model ?? `01JMODEL${String(new Set(drawnModels.map((m) => m.id)).size + 1).padStart(18, '0')}`;
      const have = drawnModels.filter((m) => m.id === id).length;
      if (sent.model !== undefined && sent.base !== have) return json({ error: 'conflict', current: have }, 409);
      const made = { id, version: have + 1, createdBy: window.__drawnByOther__ ? 'another-account' : ME, createdAt: Math.floor(Date.now() / 1000), drawing: sent.drawing, signedBy: null };
      drawnModels.push(made);
      return json(made);
    }
    const signing = /^(.*)\/drawn-models\/([^/]+)\/versions\/(\d+)\/sign$/.exec(p);
    if (signing && signing[1] === org && method === 'POST') {
      const v = drawnModels.find((m) => m.id === decodeURIComponent(signing[2]!) && m.version === Number(signing[3]));
      if (!v) return json({ error: 'not found' }, 404);
      if (v.createdBy === ME) return json({ error: 'the maker cannot sign' }, 403);
      v.signedBy = ME;
      return new Response(null, { status: 204 });
    }
    if (method === 'GET' && p === `${org}/teams`) {
      return json({ steward: false, teams: [] });
    }
    // `unproven=eos`: that platform served without its `secrets.yaml`, as an engine that names no
    // secrets would be (ADR-0044 Rule 2), so the paste card's refusal can be seen.
    const served = () => {
      const unproven = params.get('unproven');
      return treeDictionaries().map((d) =>
        d.platform === unproven ? { ...d, files: d.files.filter((f) => f.name !== 'secrets.yaml') } : d,
      );
    };
    if (method === 'GET' && p === '/engines/dictionaries') {
      return json({ engines: [], dictionaries: served().map((d) => ({ ...d, engine: 'tree', floor: false })) });
    }
    // The same for an open design (ADR-0044 Rule 4): the tree is the image's own dictionary, so nothing is pinned.
    if (method === 'GET' && /^\/organisations\/[^/]+\/designs\/[^/]+\/engines$/.test(p)) {
      return json({ engines: [], dictionaries: served().map((d) => ({ ...d, engine: 'tree', floor: true })), steward: false, stamp: 'tree' });
    }
    // The tab checks this before each paste; the tree never changes under it.
    if (method === 'GET' && /^\/organisations\/[^/]+\/designs\/[^/]+\/engines\/stamp$/.test(p)) {
      return json({ stamp: 'tree' });
    }
    if (method === 'GET' && p === '/organisations') {
      // `orgs=many` (sign-off ui-r1-narrow): two more organisations and a practice space, for Home's list and picker.
      if (params.get('orgs') === 'many') {
        return json([
          { organisation_id: ORG_ID, display_name: 'Drive Org' },
          { organisation_id: 'org-drive-2', display_name: 'Riverside clinic' },
          { organisation_id: 'org-drive-3', display_name: 'Harbour office' },
          { organisation_id: 'org-drive-practice', display_name: 'Practice space', practice: true },
        ]);
      }
      return json([{ organisation_id: ORG_ID, display_name: 'Drive Org' }]);
    }
    // The overview scene (ADR-0095, card d44): our sites, a branch, customer sites, designs in each, and the links
    // and connection points the estate index would answer for them.
    if (scene === 'overview') {
      const answer = overviewAnswer(p, method, requestBody);
      if (answer != null) return answer;
    }
    if (method === 'GET' && p === `${org}/scopes`) {
      return json([
        {
          scope_id: SCOPE_ID,
          parent_scope_id: null,
          kind: 'network',
          display_name: scene === 'print-loft' ? 'Loft' : 'Drive network',
          depth: 0,
          path: 'drive',
          capability: 'steward',
        },
      ]);
    }
    if (method === 'GET' && p === `${org}/designs`) {
      return json(
        [...designs.entries()].map(([id, entry]) => ({
          design_id: id,
          scope_id: SCOPE_ID,
          created_at_unix: Math.floor(Date.now() / 1000),
          created_by: ME,
          capability,
          latest_version: entry.version,
          name: entry.name ?? null,
        })).concat(
          scene === 'overview'
            ? overviewDesigns.map(([design_id, scope_id, name]) => ({ design_id, scope_id, created_at_unix: Math.floor(Date.now() / 1000), created_by: ME, capability: 'read', latest_version: 1, name }))
            : [],
        ),
      );
    }
    if (method === 'GET' && p === `${org}/designs/${DESIGN_ID}/history`) {
      return json(log.map((e, i) => ({ seq: i + 1, entry_type: i === 0 ? 'create' : 'update', chain_key_epoch: 1, design_version: i + 1, at_unix: e.atUnix, actor: e.actor })));
    }
    if (method === 'GET' && p === `${org}/designs/${DESIGN_ID}/ai-ideas`) {
      return json(window.__aiIdeas__ ?? []);
    }
    if (method === 'GET' && p === `${org}/designs/${DESIGN_ID}/verify`) {
      return json({ outcome: 'verified', entries: log.length });
    }
    if (method === 'GET' && p === `${org}/designs/${DESIGN_ID}` && u.searchParams.has('version')) {
      const hit = log[Number(u.searchParams.get('version')) - 1];
      if (!hit) return new Response('no such version\n', { status: 404 });
      return new Response(hit.bytes as BodyInit, {
        status: 200,
        headers: { 'fathom-design-version': u.searchParams.get('version')!, 'fathom-payload-schema-version': String(minor) },
      });
    }
    // A new design (Home's New design, or the sample): kept in memory beside the seeded one.
    if (method === 'POST' && p === `${org}/scopes/${SCOPE_ID}/designs`) {
      const id = `design-${newUlid()}`;
      designs.set(id, { version: 1, bytes: requestBody.slice(4) });
      return json({ design_id: id, scope_id: SCOPE_ID, created_at_unix: Math.floor(Date.now() / 1000), created_by: ME, capability, latest_version: 1, name: null });
    }
    const nameMatch = /^\/organisations\/[^/]+\/designs\/([^/]+)\/name$/.exec(p);
    if (method === 'POST' && nameMatch) {
      const entry = designs.get(nameMatch[1]);
      if (!entry) return new Response('no such design\n', { status: 404 });
      entry.name = new TextDecoder().decode(requestBody) || undefined;
      return new Response('', { status: 200 });
    }
    const designMatch = /^\/organisations\/[^/]+\/designs\/([^/]+)$/.exec(p);
    if (method === 'GET' && designMatch) {
      const entry = designs.get(designMatch[1]);
      if (!entry) return new Response('no such design\n', { status: 404 });
      return new Response(entry.bytes as BodyInit, {
        status: 200,
        headers: {
          'fathom-design-version': String(entry.version),
          'fathom-payload-schema-version': String(minor),
        },
      });
    }
    const versionsMatch = /^\/organisations\/[^/]+\/designs\/([^/]+)\/versions$/.exec(p);
    if (method === 'POST' && versionsMatch) {
      if (window.__failSaves__) return new Response('the server is not taking saves right now\n', { status: 503 });
      const entry = designs.get(versionsMatch[1]);
      if (!entry) return new Response('no such design\n', { status: 404 });
      const base = Number(u.searchParams.get('base'));
      if (base !== entry.version) {
        return new Response(`the design is at version ${entry.version}; this save was based on version ${base}\n`, {
          status: 409,
        });
      }
      const nextVersion = entry.version + 1;
      const nextBytes = requestBody.slice(4);
      designs.set(versionsMatch[1], { ...entry, version: nextVersion, bytes: nextBytes });
      if (versionsMatch[1] === DESIGN_ID) log.push({ bytes: nextBytes, atUnix: Math.floor(Date.now() / 1000), actor: ME });
      window.__saveCount__ += 1;
      if (verifyEngine) {
        try {
          verifyEngine.loadPlain(nextBytes);
        } catch (e) {
          window.__saveLoadFailures__.push(`save at version ${nextVersion} does not load through the engine: ${e instanceof Error ? e.message : String(e)}`);
        }
      }
      return new Response(`${nextVersion}\n`, { status: 200 });
    }
    // Doc files: kept in memory, answered the way `store_file` does (`{id} {media}`, and for a
    // picture `{id} image {sha256} {size}` from the page's `.../files/v2`; this harness keeps the
    // bytes it was sent, where the real server keeps a cleaned copy).
    if (method === 'POST' && (p === `${org}/designs/${DESIGN_ID}/files` || p === `${org}/designs/${DESIGN_ID}/files/v2`)) {
      const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), (x) => x.toString(16).padStart(2, '0')).join('');
      const head = String.fromCharCode(...requestBody.slice(0, 5));
      const media = head === '%PDF-' ? 'pdf' : requestBody[0] === 0x89 ? 'image' : 'text';
      driveFiles[id] = requestBody;
      window.__uploads__.push(bytesToLatin1(requestBody));
      if (media === 'image') {
        const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', requestBody as BufferSource));
        const hash = Array.from(digest, (x) => x.toString(16).padStart(2, '0')).join('');
        return new Response(`${id} image ${hash} ${requestBody.length}\n`, { status: 200 });
      }
      return new Response(`${id} ${media}\n`, { status: 200 });
    }
    if (method === 'DELETE' && p.startsWith(`${org}/designs/${DESIGN_ID}/files/`)) {
      const key = p.split('/').pop() ?? '';
      if (!(key in driveFiles)) return new Response('no such file\n', { status: 404 });
      delete driveFiles[key];
      window.__deleted__.push(key);
      return new Response('deleted\n', { status: 200 });
    }
    if (method === 'GET' && p.startsWith(`${org}/designs/${DESIGN_ID}/files/`)) {
      const hit = driveFiles[p.split('/').pop() ?? ''];
      return hit ? new Response(hit as BodyInit, { status: 200 }) : new Response('no such file\n', { status: 404 });
    }
    if (p === `${org}/field-definitions` || p.startsWith(`${org}/field-definitions/`)) {
      const rest = p.slice(`${org}/field-definitions`.length).split('/').filter(Boolean);
      const sent = requestBody.length > 0 ? JSON.parse(new TextDecoder().decode(requestBody)) : {};
      if (method === 'GET') return json({ definitions: fieldDefs });
      if (method === 'POST' && rest.length === 0) {
        const made = { id: `01ARZ3NDEKTSV4RRFFQ69G5F${String(fieldDefs.length + 10)}`, kind: sent.kind, name: sent.name, type: sent.type, choices: sent.choices ?? [], version: 1, createdBy: ME, archived: false };
        fieldDefs.push(made);
        return json(made);
      }
      const hit = fieldDefs.find((d) => d.id === rest[0]);
      if (!hit) return new Response('no such field\n', { status: 404 });
      if (rest[1] === 'archive') hit.archived = true;
      else Object.assign(hit, { name: sent.name ?? hit.name, choices: sent.choices ?? hit.choices });
      hit.version += 1;
      return json(hit);
    }
    if (p === `${org}/designs/${DESIGN_ID}/corrections` || p.startsWith(`${org}/designs/${DESIGN_ID}/corrections/`)) {
      const rest = p.slice(`${org}/designs/${DESIGN_ID}/corrections`.length).split('/').filter(Boolean);
      const drawer = capability !== 'read';
      if (method === 'GET') return json(drawer ? corrections : corrections.filter((c) => c.sender === ME));
      const sent = requestBody.length > 0 ? JSON.parse(new TextDecoder().decode(requestBody)) : {};
      if (method === 'POST' && rest.length === 0) {
        const made: MockCorrection = {
          id: `01JCORRECTION0000000000000${corrections.length + 1}`, designId: DESIGN_ID, cable: sent.cable, kind: sent.kind,
          text: String(sent.text ?? '').trim().replace(/\s+/g, ' '), sender: ME, senderName: 'Drive User', createdAt: Date.now(),
          state: 'open', decidedBy: null, decidedAt: null, version: 1,
        };
        corrections.push(made);
        return json(made);
      }
      if (method === 'POST' && rest.length === 2) {
        if (!drawer) return new Response('not authorised\n', { status: 403 });
        const hit = corrections.find((c) => c.id === rest[0]);
        if (!hit) return new Response('no such correction\n', { status: 404 });
        if (rest[1] === 'reopen') {
          if (hit.state !== 'accepted' || hit.version !== sent.ifVersion) return new Response(`that correction is ${hit.state}\n`, { status: 409 });
          Object.assign(hit, { state: 'open', decidedBy: null, decidedAt: null, version: hit.version + 1 });
          return json(hit);
        }
        if (hit.state !== 'open' || hit.version !== sent.ifVersion) return new Response(`that correction was already ${hit.state}\n`, { status: 409 });
        hit.state = rest[1] === 'accept' ? 'accepted' : 'dismissed';
        if (hit.state === 'dismissed') hit.text = '';
        hit.decidedBy = ME;
        hit.decidedAt = Date.now();
        hit.version += 1;
        return json(hit);
      }
    }
    if (p === `${org}/designs/${DESIGN_ID}/counts` || p.startsWith(`${org}/designs/${DESIGN_ID}/counts/`) || p === `${org}/designs/${DESIGN_ID}/verified`) {
      if (window.__noSignal__) throw new TypeError('Failed to fetch');
      const drawer = capability !== 'read';
      const rest = p.slice(`${org}/designs/${DESIGN_ID}/counts`.length).split('/').filter(Boolean);
      if (p.endsWith('/verified')) return json([]);
      const sent = requestBody.length > 0 ? JSON.parse(new TextDecoder().decode(requestBody)) : {};
      if (method === 'GET' && rest.length === 0) return json((drawer ? counts : counts.filter((c) => c.startedBy === ME)).map((c) => countJson(c, false)));
      if (method === 'POST' && rest.length === 0) {
        const made: MockCount = {
          id: `01JCOUNT00000000000000000${counts.length + 1}`, scope: sent.scope, scopeKind: sent.scopeKind, note: String(sent.note ?? ''),
          startedBy: ME, createdAt: Date.now(), state: 'open', finishedAt: null, decidedBy: null, decidedAt: null, version: 1, scans: [],
        };
        counts.unshift(made);
        return json(countJson(made, false));
      }
      const hit = counts.find((c) => c.id === rest[0]);
      if (!hit || (!drawer && hit.startedBy !== ME)) return new Response('no such count\n', { status: 404 });
      if (method === 'GET' && rest.length === 1) return json(countJson(hit, true));
      if (method === 'POST' && rest[1] === 'scans') {
        if (hit.state !== 'open') return new Response('that count is not open\n', { status: 409 });
        const scan: MockScan = { id: `01JSCAN0000000000000000${String(hit.scans.length + 10)}`, countId: hit.id, bucket: sent.bucket, node: sent.node ?? null, read: sent.read, scannedBy: ME, scannedByName: 'Drive User', createdAt: Date.now() };
        hit.scans.push(scan);
        return json(scan);
      }
      if (method === 'POST' && (rest[1] === 'finish' || rest[1] === 'accept' || rest[1] === 'dismiss')) {
        if (rest[1] !== 'finish' && !drawer) return new Response('not authorised\n', { status: 403 });
        const want = rest[1] === 'finish' ? 'open' : 'finished';
        if (hit.state !== want || hit.version !== sent.ifVersion) return new Response(`that count is ${hit.state}\n`, { status: 409 });
        hit.state = rest[1] === 'finish' ? 'finished' : rest[1] === 'accept' ? 'accepted' : 'dismissed';
        if (rest[1] === 'finish') hit.finishedAt = Date.now();
        else {
          hit.decidedBy = ME;
          hit.decidedAt = Date.now();
        }
        if (hit.state === 'dismissed') {
          hit.note = '';
          hit.scans = hit.scans.map((x) => ({ ...x, read: '' }));
        }
        hit.version += 1;
        return json(countJson(hit, false));
      }
    }
    if (method === 'GET' && p === '/catalogue/models') {
      return json(cat.list);
    }
    if (method === 'GET' && p.startsWith('/catalogue/models/')) {
      const parts = p.split('/');
      const vendor = decodeURIComponent(parts[3] ?? '');
      const model = decodeURIComponent(parts[4] ?? '');
      const hit = cat.models[`${vendor}/${model}`];
      return hit ? json(hit) : new Response('no such model\n', { status: 404 });
    }
    return realFetch(input as RequestInfo, init);
  };

  setSession({
    sessionId: 'drive-session',
    kind: 'steward',
    token: new Uint8Array(32),
    sessionKeyPair: await generateKeyPair(),
    expiresAtUnix: Math.floor(Date.now() / 1000) + 36_000,
    address: 'drive@fathom.test',
    accountId: ME,
  });

  // A render counter `ChassisNode.tsx` adds to when this is a number; under
  // `StrictMode` in dev a count is up to twice a production one.
  (window as unknown as { __cn: number }).__cn = 0;

  // The same two the client's own entry draws (`main.tsx`): the app, and the one hint card for the page.
  createRoot(document.getElementById('root')!).render(
    <StrictMode>
      <App />
      <Hints />
    </StrictMode>,
  );
}

void main();
