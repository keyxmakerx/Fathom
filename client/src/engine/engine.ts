// ADR-0052 §1's browser engine client: boot the module, hand it both
// dictionaries, paste, and read the typed reply back. The redaction gate
// itself never runs here — it runs inside `fathom-wasm` (CLAUDE.md rule 4)
// — this file only speaks the wire protocol to it.
import { concatBytes, fromHex, lp } from '../crypto/bytes';
import { fetchDesignEngines, fetchServedDictionaries, type DesignEngines } from '../api/engines';
import { cableGestureFrame, fieldGestureFrame, packDict, pasteFrame, type CableEnd, type PastePlatform, type PlatformDictionary } from './frames';
import { decodeReply, type FaceRow } from './protocol';
import { ERRORS, FACES, OPCODES, errorName } from './protocol.constants';
import { type ByteLoader, type EngineWasm, fetchLoader, loadWasm } from './wasm';

/** Where `Engine.init` gets the dictionaries it hands the redaction gate.
 *
 * - `'server'` (the app): the enabled engines' dictionaries, `GET /engines/dictionaries`
 *   (ADR-0044 Phase 5). What the gate redacts depends on what the operator installed.
 * - `{ design }` (an open design): the version of each engine that design reads with
 *   (ADR-0044 Rule 4), `GET /organisations/{o}/designs/{d}/engines`.
 * - `'none'`: no dictionary at all, for a caller that never pastes (the vault's key
 *   derivation). A paste is refused by the module itself (`no statement dictionary is loaded`).
 * - a list: these dictionaries, for tests (`./treeDictionaries`). */
export type DictionarySource = 'server' | 'none' | { design: { organisationId: string; designId: string } } | readonly PlatformDictionary[];

const DEFAULT_MODULE_URL = '/engine/fathom_wasm.wasm';

/** One of `protocol.rs`'s `ERR_*` codes, surfaced as a typed exception rather
 * than a bare string — a caller that wants the code (to offer `ERR_LINK_CHOICE`
 * as buttons, say) does not have to parse it back out of a message. */
export class EngineError extends Error {
  readonly code: number;
  readonly detail: string;

  constructor(code: number, detail: string) {
    super(`fathom-wasm: ${errorName(code) ?? `error ${code}`}: ${detail}`);
    this.name = 'EngineError';
    this.code = code;
    this.detail = detail;
  }
}

/** The module trapped (a panic is an `unreachable`) or ran out of memory mid-call. Its memory is in an
 * unknown state, so the `Engine` that threw this answers nothing afterwards: discard it and boot another. */
export class EngineTrap extends Error {
  readonly cause: unknown;

  constructor(detail: string, cause: unknown) {
    super(`fathom-wasm trapped: ${detail}`);
    this.name = 'EngineTrap';
    this.cause = cause;
  }
}

export interface PasteSummary {
  nodes: number;
  edges: number;
  residueLines: number;
  secretsRedacted: number;
  unresolvedCount: number;
  deviceId: string;
  hostname: string;
  platform: string;
}

/** `FACE_RESIDUE`: one line the parser did not bind. */
export interface ResidueRow {
  line: number;
  text: string;
  reason: string;
}

/** `FACE_UNRESOLVED`: one reference the capture named and did not contain. */
export interface UnresolvedRow {
  name: string;
  edgeKind: string;
  line: number;
}

/** `FACE_PASTE_LINE` (ADR-0052 §2): one ledger line's fate — the drawer's
 * gutter mark. `outcome` is one of the four wire words `built`/`kept`/`noise`/
 * `quarantined`, never a Rust variant name (`protocol.rs`'s own discipline). */
export interface PasteLineRow {
  ordinal: number;
  outcome: string;
  byteStart: number;
  byteEnd: number;
  nodeId: string;
  fields: string;
  reason: string;
}

/** `FACE_DROP` (ADR-0052 §2): one value the gate destroyed. No original
 * length travels — the span is the fixed-width marker's, not the secret's
 * (`protocol.rs`'s own note on `FACE_DROP`). */
export interface DropRow {
  ordinal: number;
  markerStart: number;
  markerEnd: number;
  label: string;
  detectors: string;
}

/** `FACE_JOIN` (#444): how one object of a second unit's paste stands against its HA pair. Names
 * only, as the gated text gave them; never a value. `node` is the pair's node, empty for `only`. */
export interface JoinRow {
  outcome: 'agrees' | 'differs' | 'own' | 'only';
  kind: string;
  name: string;
  node: string;
}

export interface PasteResult {
  summary: PasteSummary;
  residue: ResidueRow[];
  unresolved: UnresolvedRow[];
  /** `FACE_CAPTURE`: the paste as the redaction gate left it. Empty when the
   * reply carried none (`encode_paste_reply` omits the row when the field is
   * empty). */
  capture: string;
  /** `FACE_SHAPE`: the estate's drift-detection digest, opaque to this
   * client — never parsed, truncated or displayed as a seal
   * (`protocol.rs`'s own warning on `FACE_SHAPE`). */
  shape: string;
  /** `FACE_PASTE_LINE` rows, one per ledger line, in ledger order. */
  lines: PasteLineRow[];
  /** `FACE_DROP` rows, one per destroyed value. */
  drops: DropRow[];
  /** `FACE_JOIN` rows: present only when the paste joined an HA pair as its next unit. */
  join: JoinRow[];
}

// --- OP_TRACE (opcode 35), ADR-0061 item 9 ---------------------------------
//
// `FACE_TR_HEAD`, then each hop's `FACE_TR_HOP` followed by its `FACE_TR_POL`
// rows. Every string is composed in Rust; this decoder only splits the joined
// lists. The verdict words (allowed, blocked, reachable…) are never produced.

/** A policy a firewall hop reads, with this flow's match state. */
export interface TracePolicy {
  id: string;
  ordinal: string;
  name: string;
  action: string;
  state: "matches" | "doesn't match" | "can't tell";
  reason: string;
  /** False only for `doesn't match`. */
  couldAffect: boolean;
}

export interface TraceHop {
  n: number;
  /** `pool`: a load balancer's virtual address, where the walk hands over to its members (ADR-0093). */
  kind: 'start' | 'device' | 'cable' | 'switch' | 'tunnel' | 'pool' | 'end' | 'stop';
  title: string;
  detail: string[];
  /** Display ids of the nodes to light on the canvas. */
  nodes: string[];
  why: string;
  source: string;
  /** The zone words at a firewall, e.g. `lan to wan`; empty elsewhere. */
  scope: string;
  policies: TracePolicy[];
  /** Rules that could not be placed on this hop (an unscoped set). */
  unplaced: TracePolicy[];
  unplacedWhy: string;
  /** #444: at an HA pair, its units' names (the hop names the pair, never a unit); empty elsewhere. */
  pair?: string[];
  /** #444: the hop before it in the walk is at the same pair, which has said why it names no unit. */
  pairSaid?: true;
}

/** One walk of a trace's own, or of a pool member's (its hops, and why it stopped short). */
export interface TraceWalk {
  /** Why the walk stopped short; empty when it got to the far end. */
  stopped: string;
  hops: TraceHop[];
}

/** One pool member after a walk that ended on a virtual address (ADR-0093): the walk to it, and the reply. */
export interface TraceMember {
  /** `10.50.0.21:443 · web-1`. */
  label: string;
  to: TraceWalk;
  back: TraceWalk;
  /** Where the reply goes, and why; empty when that is not established. */
  backNote: string;
}

export interface TraceResult {
  from: string;
  to: string;
  flow: string;
  /** Why the trace stopped short; empty when it reached the far end. */
  stopped: string;
  hops: TraceHop[];
  /** Empty unless the walk ended on a load balancer's virtual address. */
  members: TraceMember[];
}

function lines(s: string): string[] {
  return s === '' ? [] : s.split('\n');
}

function readTraceReply(rows: FaceRow[]): TraceResult {
  const head = rows[0];
  if (!head || head.role !== FACES.FACE_TR_HEAD) {
    throw new Error(`OP_TRACE reply: record 0 is not the FACE_TR_HEAD (got role ${head?.role})`);
  }
  const ownHops: TraceHop[] = [];
  let hops = ownHops;
  const members: TraceMember[] = [];
  for (const row of rows.slice(1)) {
    if (row.role === FACES.FACE_TR_MEMBER) {
      const walk: TraceWalk = { stopped: row.strings[3], hops: [] };
      if (row.strings[2] === 'to') {
        members.push({ label: row.strings[1], to: walk, back: { stopped: '', hops: [] }, backNote: '' });
      } else {
        const m = members[members.length - 1];
        if (!m) throw new Error('OP_TRACE reply: a member reply arrived before its walk');
        m.back = walk;
        m.backNote = row.strings[4];
      }
      hops = walk.hops;
    } else if (row.role === FACES.FACE_TR_HOP) {
      const [scope = '', unplacedWhy = '', pair = ''] = row.strings[7].split('\n');
      const before = hops[hops.length - 1];
      const said = pair !== '' && before !== undefined && (before.pair?.length ?? 0) > 0 && before.title === row.strings[2];
      hops.push({
        ...(said ? { pairSaid: true as const } : {}),
        n: parseCount(row.strings[0], 'trace hop number'),
        kind: row.strings[1] as TraceHop['kind'],
        title: row.strings[2],
        detail: lines(row.strings[3]),
        nodes: lines(row.strings[4]),
        why: row.strings[5],
        source: row.strings[6],
        scope,
        policies: [],
        unplaced: [],
        unplacedWhy,
        pair: pair === '' ? [] : pair.split('\t'),
      });
    } else if (row.role === FACES.FACE_TR_POL) {
      const hop = hops[hops.length - 1];
      if (!hop) {
        throw new Error('OP_TRACE reply: FACE_TR_POL arrived before any FACE_TR_HOP');
      }
      const state = row.strings[5] as TracePolicy['state'];
      const policy: TracePolicy = {
        id: row.strings[1],
        ordinal: row.strings[2],
        name: row.strings[3],
        action: row.strings[4],
        state,
        reason: row.strings[6],
        couldAffect: state !== "doesn't match",
      };
      (row.strings[7] === 'unplaced' ? hop.unplaced : hop.policies).push(policy);
    } else {
      throw new Error(`OP_TRACE reply: unexpected role ${row.role} (${row.roleName ?? 'unknown'})`);
    }
  }
  return { from: head.strings[0], to: head.strings[1], flow: head.strings[2], stopped: head.strings[3], hops: ownHops, members };
}

// --- OP_INSIDE (opcode 26), UI-SPEC "Inside a box" -------------------------
//
// `crates/fathom-wasm/src/protocol.rs`'s `encode_inside_reply`: one
// `FACE_INSIDE` head record, then `FACE_IN_IFACE` records each immediately
// followed by that interface's own `FACE_IN_UNIT` children, then every
// `FACE_IN_ZONE`, then `FACE_IN_SET` records each immediately followed by
// that set's own `FACE_IN_POLICY` children (already in the ordinal order the
// device reads them — `tests/inside.rs`'s own property 1, never re-sorted
// here), then `FACE_IN_ROUTE` records each immediately followed by that
// route's own `FACE_IN_PROTO` children, then every `FACE_IN_TUNNEL`. A
// live element that is not a `Device` (or one with nothing recorded yet)
// comes back as zero rows — `tests/inside.rs`'s
// `a_live_non_device_comes_back_empty` — decoded below to every field
// empty, not thrown as an error: UI-SPEC "Absent is drawn as absent."

/** One `FACE_IN_UNIT` row — a logical unit under an interface. `zoneId`/
 * `zoneName` are empty when the config names no zone for it (read off a
 * live `ZoneMember` edge, never inferred — `tests/inside.rs`'s
 * `a_units_zone_is_read_not_inferred`); `tunnel` is empty unless a live
 * `Tunnel.bind_interface` names this unit. */
export interface InsideUnit {
  id: string;
  interfaceId: string;
  label: string;
  /** Already comma-joined by the module (`protocol.rs`'s own note: "a
   * string a reader is shown is a string this side composed"). */
  addresses: string;
  zoneId: string;
  zoneName: string;
  tunnel: string;
}

/** One `FACE_IN_IFACE` row, with its `FACE_IN_UNIT` children gathered under
 * it. An interface with no unit at all is still a row — `unitCount` is `0`
 * and `units` is empty (`tests/inside.rs`'s `ge-0/0/2`, "description-only",
 * still a row). */
export interface InsideInterface {
  id: string;
  name: string;
  kindWord: string;
  unitCount: number;
  units: InsideUnit[];
}

/** One `FACE_IN_ZONE` row — "zones are regions inside the box" (UI-SPEC
 * "Inside a box"). `members` is the count the module walked; the regions
 * page draws are the units above whose `zoneId` names this zone's `id`. */
export interface InsideZone {
  id: string;
  name: string;
  members: number;
}

/** One `FACE_IN_POLICY` row — a rung on the ordinal rail. `action` is the
 * stored token verbatim (`permit`/`deny`/`reject`, `schema/enums/policy_action.yaml`),
 * never a verdict: "Fathom never says permitted or denied" (UI-SPEC "Inside
 * a box"). `enabled` is the wire's own three-state-safe string (`"1"`/`"0"`),
 * carried through rather than collapsed to a boolean the caller cannot tell
 * "off" apart from "the field forgot to say." */
export interface InsidePolicy {
  id: string;
  setId: string;
  ordinal: string;
  name: string;
  action: string;
  enabled: string;
  description: string;
}

/** One `FACE_IN_SET` row, with its `FACE_IN_POLICY` children already in
 * device order — "a policy set is a stack with an ordinal rail — a rack of
 * rules" (UI-SPEC "Inside a box"). `scope` is the zone pair in the device's words
 * ("from trust to untrust"), empty where the set records none (an OPNsense rules
 * paste), so this client draws nothing rather than inventing one. */
export interface InsidePolicySet {
  id: string;
  scope: string;
  policyCount: number;
  policies: InsidePolicy[];
}

/** One `FACE_IN_PROTO` row — a routing protocol instance's adjacency count,
 * never a listing of the adjacencies themselves (`tests/inside.rs`'s
 * `a_routing_protocol_counts_its_adjacencies`: "counted, not listed"). */
export interface InsideProtocol {
  id: string;
  instanceId: string;
  protocol: string;
  adjacencies: number;
}

/** One `FACE_IN_ROUTE` row, with its `FACE_IN_PROTO` children. */
export interface InsideRoute {
  id: string;
  name: string;
  protocols: InsideProtocol[];
}

/** One `FACE_IN_TUNNEL` row — `unit` names the interface unit it binds
 * (`tests/inside.rs`'s `the_tunnel_names_the_unit_it_binds`), so a caller
 * never has to cross the picture to draw the line back. */
export interface InsideTunnel {
  id: string;
  name: string;
  unit: string;
}

/** `OP_INSIDE` decoded. Everything empty (`deviceId`/`hostname` `''`, every
 * band an empty array, `unzoned` `0`) is the reply's own empty state — a
 * live element that named nothing this stop can draw, not an error and not
 * a field this client invents text for. */
export interface InsideFaces {
  deviceId: string;
  hostname: string;
  interfaces: InsideInterface[];
  zones: InsideZone[];
  policySets: InsidePolicySet[];
  routes: InsideRoute[];
  tunnels: InsideTunnel[];
  /** Slot 7's third decimal — units that name no zone at all
   * (`tests/inside.rs`: "ge-0/0/1.10 is in no zone, and that is reported
   * rather than blank"). The units themselves are still findable in
   * `interfaces[].units` by an empty `zoneId`; this is the count the head
   * itself already carries, read once rather than recomputed. */
  unzoned: number;
}

const EMPTY_INSIDE: InsideFaces = {
  deviceId: '',
  hostname: '',
  interfaces: [],
  zones: [],
  policySets: [],
  routes: [],
  tunnels: [],
  unzoned: 0,
};

function readInsideReply(rows: FaceRow[]): InsideFaces {
  if (rows.length === 0) {
    return EMPTY_INSIDE;
  }
  const head = rows[0];
  if (!head || head.role !== FACES.FACE_INSIDE) {
    throw new Error(`OP_INSIDE reply: record 0 is not the FACE_INSIDE head (got role ${head?.role})`);
  }
  const deviceId = head.strings[0];
  const hostname = head.strings[1];
  const tailParts = head.strings[7].split(' ');
  if (tailParts.length !== 3) {
    throw new Error(`OP_INSIDE reply: head slot 7 is "${head.strings[7]}", not three space-separated counts`);
  }
  const unzoned = parseCount(tailParts[2], 'inside head tail slot 2 (unzoned)');

  const interfaces: InsideInterface[] = [];
  const zones: InsideZone[] = [];
  const policySets: InsidePolicySet[] = [];
  const routes: InsideRoute[] = [];
  const tunnels: InsideTunnel[] = [];

  let currentIface: InsideInterface | null = null;
  let currentSet: InsidePolicySet | null = null;
  let currentRoute: InsideRoute | null = null;

  for (const row of rows.slice(1)) {
    switch (row.role) {
      case FACES.FACE_IN_IFACE:
        currentIface = {
          id: row.strings[0],
          name: row.strings[1],
          kindWord: row.strings[2],
          unitCount: parseCount(row.strings[3], 'interface unit count'),
          units: [],
        };
        interfaces.push(currentIface);
        break;
      case FACES.FACE_IN_UNIT:
        if (!currentIface) {
          throw new Error('OP_INSIDE reply: FACE_IN_UNIT arrived before any FACE_IN_IFACE');
        }
        currentIface.units.push({
          id: row.strings[0],
          interfaceId: row.strings[1],
          label: row.strings[2],
          addresses: row.strings[3],
          zoneId: row.strings[4],
          zoneName: row.strings[5],
          tunnel: row.strings[6],
        });
        break;
      case FACES.FACE_IN_ZONE:
        zones.push({
          id: row.strings[0],
          name: row.strings[1],
          members: parseCount(row.strings[2], 'zone member count'),
        });
        break;
      case FACES.FACE_IN_SET:
        currentSet = {
          id: row.strings[0],
          scope: row.strings[1],
          policyCount: parseCount(row.strings[2], 'policy set count'),
          policies: [],
        };
        policySets.push(currentSet);
        break;
      case FACES.FACE_IN_POLICY:
        if (!currentSet) {
          throw new Error('OP_INSIDE reply: FACE_IN_POLICY arrived before any FACE_IN_SET');
        }
        currentSet.policies.push({
          id: row.strings[0],
          setId: row.strings[1],
          ordinal: row.strings[2],
          name: row.strings[3],
          action: row.strings[4],
          enabled: row.strings[5],
          description: row.strings[6],
        });
        break;
      case FACES.FACE_IN_ROUTE:
        currentRoute = { id: row.strings[0], name: row.strings[1], protocols: [] };
        routes.push(currentRoute);
        break;
      case FACES.FACE_IN_PROTO:
        if (!currentRoute) {
          throw new Error('OP_INSIDE reply: FACE_IN_PROTO arrived before any FACE_IN_ROUTE');
        }
        currentRoute.protocols.push({
          id: row.strings[0],
          instanceId: row.strings[1],
          protocol: row.strings[2],
          adjacencies: parseCount(row.strings[3], 'protocol adjacency count'),
        });
        break;
      case FACES.FACE_IN_TUNNEL:
        tunnels.push({ id: row.strings[0], name: row.strings[1], unit: row.strings[2] });
        break;
      default:
        throw new Error(`OP_INSIDE reply: unexpected role ${row.role} (${row.roleName ?? 'unknown'})`);
    }
  }

  return { deviceId, hostname, interfaces, zones, policySets, routes, tunnels, unzoned };
}

function parseCount(value: string, what: string): number {
  const n = Number.parseInt(value, 10);
  if (!Number.isFinite(n)) {
    throw new Error(`${what} is not a decimal count: "${value}"`);
  }
  return n;
}

function readPasteReply(rows: FaceRow[]): PasteResult {
  const head = rows[0];
  if (!head || head.role !== FACES.FACE_PASTE) {
    throw new Error(`OP_PASTE reply: record 0 is not the FACE_PASTE summary (got role ${head?.role})`);
  }
  const summary: PasteSummary = {
    nodes: parseCount(head.strings[0], 'summary slot 0 (nodes)'),
    edges: parseCount(head.strings[1], 'summary slot 1 (edges)'),
    residueLines: parseCount(head.strings[2], 'summary slot 2 (residue lines)'),
    secretsRedacted: parseCount(head.strings[3], 'summary slot 3 (secrets redacted)'),
    unresolvedCount: parseCount(head.strings[4], 'summary slot 4 (unresolved)'),
    deviceId: head.strings[5],
    hostname: head.strings[6],
    platform: head.strings[7],
  };

  const residue: ResidueRow[] = [];
  const unresolved: UnresolvedRow[] = [];
  const lines: PasteLineRow[] = [];
  const drops: DropRow[] = [];
  const join: JoinRow[] = [];
  let capture = '';
  let shape = '';

  for (const row of rows.slice(1)) {
    switch (row.role) {
      case FACES.FACE_RESIDUE:
        residue.push({
          line: parseCount(row.strings[0], 'residue line'),
          text: row.strings[1],
          reason: row.strings[2],
        });
        break;
      case FACES.FACE_UNRESOLVED:
        unresolved.push({
          name: row.strings[0],
          edgeKind: row.strings[1],
          line: parseCount(row.strings[2], 'unresolved line'),
        });
        break;
      case FACES.FACE_CAPTURE:
        capture = row.strings[0];
        break;
      case FACES.FACE_SHAPE:
        shape = row.strings[0];
        break;
      case FACES.FACE_PASTE_LINE:
        lines.push({
          ordinal: parseCount(row.strings[0], 'paste line ordinal'),
          outcome: row.strings[1],
          byteStart: parseCount(row.strings[2], 'paste line byte start'),
          byteEnd: parseCount(row.strings[3], 'paste line byte end'),
          nodeId: row.strings[4],
          fields: row.strings[5],
          reason: row.strings[6],
        });
        break;
      case FACES.FACE_DROP:
        drops.push({
          ordinal: parseCount(row.strings[0], 'drop ordinal'),
          markerStart: parseCount(row.strings[1], 'drop marker start'),
          markerEnd: parseCount(row.strings[2], 'drop marker end'),
          label: row.strings[3],
          detectors: row.strings[4],
        });
        break;
      case FACES.FACE_JOIN: {
        const outcome = row.strings[0];
        if (outcome !== 'agrees' && outcome !== 'differs' && outcome !== 'own' && outcome !== 'only') {
          throw new Error(`OP_PASTE reply: a join row's outcome is ${JSON.stringify(outcome)}`);
        }
        join.push({ outcome, kind: row.strings[1], name: row.strings[2], node: row.strings[3] });
        break;
      }
      default:
        throw new Error(`OP_PASTE reply: unexpected role ${row.role} (${row.roleName ?? 'unknown'})`);
    }
  }

  return { summary, residue, unresolved, capture, shape, lines, drops, join };
}

// --- OP_CHECKS (32) and OP_CHECK_GESTURE (33), ADR-0061 §5 -----------------

export type CheckSeverity = 'refuse' | 'warn' | 'idea';

/** One element of a finding: `id` is empty for one the gesture would mint. */
export interface CheckElement {
  id: string;
  name: string;
}

/** The rule's source. A rule with none says so in one sentence (`note` only). */
export interface CheckSource {
  /** "Publisher, document"; empty for a definitional rule. */
  title: string;
  url: string;
  note: string;
}

/** `FACE_CHECK`: one finding. */
export interface CheckFinding {
  rule: string;
  severity: CheckSeverity;
  title: string;
  fix: string;
  why: string;
  concept: string;
  source: CheckSource;
  /** Anchor first. */
  elements: CheckElement[];
  /** Buttons beside Why?, for a finding made in the browser (the IP plan's Adopt and Ignore). The
   * engine never sets these. `run` resolves to a sentence to show, or nothing. */
  actions?: readonly CheckAction[];
}

export interface CheckAction {
  label: string;
  run: () => Promise<string | void>;
}

/** `OP_CHECKS` decoded. `loadFailed` means no rule ran; `unfinished` counts rules that ran out of budget. */
export interface ChecksResult {
  refuse: number;
  warn: number;
  idea: number;
  rulesLoaded: number;
  loadFailed: boolean;
  unfinished: number;
  findings: CheckFinding[];
}

function parseSource(raw: string): CheckSource {
  // `checks.rs`: "publisher, doc \n url \n note", or the rule's one plain sentence.
  const parts = raw.split('\n');
  if (parts.length === 3) return { title: parts[0], url: parts[1], note: parts[2] };
  return { title: '', url: '', note: raw.trim() };
}

function parseElements(raw: string): CheckElement[] {
  if (raw === '') return [];
  return raw.split('\n').map((line) => {
    const tab = line.indexOf('\t');
    return tab < 0 ? { id: line, name: '' } : { id: line.slice(0, tab), name: line.slice(tab + 1) };
  });
}

function severityOf(word: string): CheckSeverity {
  return word === 'refuse' || word === 'warn' ? word : 'idea';
}

function readFinding(row: FaceRow): CheckFinding {
  const s = row.strings;
  return {
    rule: s[0],
    severity: severityOf(s[1]),
    title: s[2],
    fix: s[3],
    why: s[4],
    concept: s[5],
    source: parseSource(s[6]),
    elements: parseElements(s[7]),
  };
}

function readFindings(rows: FaceRow[], op: string): CheckFinding[] {
  return rows.map((row) => {
    if (row.role !== FACES.FACE_CHECK) {
      throw new Error(`${op} reply: unexpected role ${row.role} (${row.roleName ?? 'unknown'})`);
    }
    return readFinding(row);
  });
}

/** `FACE_PLAN_STEP` and the findings that step adds (`OP_PLAN_PREVIEW`). */
export interface PlanStepPreview {
  /** The step's node id. */
  step: string;
  ordinal: number;
  /** Why the step cannot be applied to a copy of the design; empty when it can. */
  error: string;
  /** What the step touches, read from the design: one sentence each. Never a cause. */
  impact: string[];
  touches: CheckElement[];
  /** Findings this step adds to the ones before it. */
  findings: CheckFinding[];
}

function readPlanReply(rows: FaceRow[]): PlanStepPreview[] {
  const out: PlanStepPreview[] = [];
  for (const row of rows) {
    if (row.role === FACES.FACE_PLAN_STEP) {
      const s = row.strings;
      out.push({
        step: s[0],
        ordinal: parseCount(s[1], 'plan step ordinal'),
        error: s[2],
        impact: s[3] === '' ? [] : s[3].split('\n'),
        touches: parseElements(s[4]),
        findings: [],
      });
    } else if (row.role === FACES.FACE_CHECK && out.length > 0) {
      out[out.length - 1].findings.push(readFinding(row));
    } else {
      throw new Error(`OP_PLAN_PREVIEW reply: unexpected role ${row.role} (${row.roleName ?? 'unknown'})`);
    }
  }
  return out;
}

/** A window as typed: start and end, either possibly empty. */
export interface WindowText {
  start: string;
  end: string;
}

/** `FACE_CLASH` and its `FACE_CLASH_WHO` (`OP_WORK_CLASHES`, sign-off r105). */
export interface WorkClash {
  kind: 'plan' | 'issue' | 'order';
  /** The other plan or issue. For an order, the engine gives the hold's index as asked; the page
   * puts the order's own id here and fills `order` (`clashes.ts`, `withOrders`). */
  id: string;
  title: string;
  /** 'planned' or 'doing' for a plan; 'open' for an issue. */
  stage: string;
  /** The devices both touch, in name order. */
  devices: CheckElement[];
  /** The ports both touch: the tighter clash. */
  ports: CheckElement[];
  /** The other plan's window as typed; empty for an issue. */
  window: WindowText;
  /** The plan's team (a server id), whoever it is assigned to (an account id), and its author's name. */
  team: string;
  assignedTo: string;
  author: string;
  /** A window for the other plan from when this one ends, the same length: what this plan's owner can offer. */
  theirsAfterMine: WindowText | null;
  /** The open order that holds these devices (ADR-0084 decision 18), filled by the page. */
  order?: { id: string; number: number; code: string | null; name: string; job: string; jobName: string };
  /** Work in another design, from the server (sign-off r105 part 2), filled by the page. `maybe`: the sites keep
   * different time zones and the windows come within a day. */
  elsewhere?: { design: string; designName: string | null; number: number | null; maybe: boolean };
}

/** A device, or a port on it, that an open order holds: what mode 2 of `OP_WORK_CLASHES` is asked with. */
export interface HeldThing {
  device: string;
  port: string | null;
}

/** `OP_WORK_CLASHES` on a plan, decoded. */
export interface PlanClashes {
  /** The earliest window for this plan, the same length, that meets no other plan on its devices. */
  mineFree: WindowText | null;
  clashes: WorkClash[];
}

/** `FACE_RUNNING`: a plan under way on the device, and its finished steps there, newest first. */
export interface RunningHere {
  plan: string;
  steps: string[];
}

const windowOf = (start: string, end: string): WindowText | null => (start === '' && end === '' ? null : { start, end });

function readClashesReply(rows: FaceRow[]): PlanClashes {
  if (rows.length === 0) return { mineFree: null, clashes: [] };
  const head = rows[0];
  if (head.role !== FACES.FACE_CLASH_HEAD) {
    throw new Error(`OP_WORK_CLASHES reply: record 0 is not the FACE_CLASH_HEAD (got role ${head.role})`);
  }
  const clashes: WorkClash[] = [];
  for (let i = 1; i < rows.length; i += 2) {
    const c = rows[i];
    const who = rows[i + 1];
    if (c.role !== FACES.FACE_CLASH || who?.role !== FACES.FACE_CLASH_WHO) {
      throw new Error(`OP_WORK_CLASHES reply: expected FACE_CLASH then FACE_CLASH_WHO at record ${i}`);
    }
    const s = c.strings;
    const w = who.strings;
    clashes.push({
      kind: s[0] === 'issue' || s[0] === 'order' ? s[0] : 'plan',
      id: s[1],
      title: s[2],
      stage: s[3],
      devices: parseElements(s[4]),
      ports: parseElements(s[5]),
      window: { start: s[6], end: s[7] },
      team: w[0],
      assignedTo: w[1],
      author: w[2],
      theirsAfterMine: windowOf(w[3], w[4]),
    });
  }
  return { mineFree: windowOf(head.strings[0], head.strings[1]), clashes };
}

function readRunningReply(rows: FaceRow[]): RunningHere[] {
  return rows.map((row) => {
    if (row.role !== FACES.FACE_RUNNING) {
      throw new Error(`OP_WORK_CLASHES reply: unexpected role ${row.role} (${row.roleName ?? 'unknown'})`);
    }
    return { plan: row.strings[0], steps: row.strings[1] === '' ? [] : row.strings[1].split('\n') };
  });
}

const workFrame = (mode: 0 | 1 | 2, id: string, held: readonly HeldThing[] = []): Uint8Array => {
  const tail = held.map((h) => `\n${h.device}\t${h.port ?? ''}`).join('');
  return concatBytes(new Uint8Array([mode]), new TextEncoder().encode(id + tail));
};

/** One published port as `OP_DOCKER_READ` reads it (`docker run -p`'s own terms). */
export interface DockerPortRead {
  protocol: 'tcp' | 'udp' | 'sctp';
  containerPort: number;
  hostPort: number | null;
  /** An IPv4 bind; null is the daemon's default (every host address). */
  hostAddress: string | null;
}

export interface DockerContainerRead {
  name: string;
  networks: string[];
  ports: DockerPortRead[];
}

export interface DockerNetworkRead {
  name: string;
  driver: 'bridge' | 'host' | 'none' | 'macvlan' | 'ipvlan' | 'overlay' | 'other';
  /** The paste did not say; bridge is Docker's default and a guess. */
  driverAssumed: boolean;
  subnets: string[];
  gateways: string[];
}

export interface DockerNoteRead {
  what: string;
  why: string;
}

/** `OP_DOCKER_READ`, decoded: what the Rust reader let through, and counts of what it destroyed unread. */
export interface DockerRead {
  source: 'ps' | 'compose';
  containers: DockerContainerRead[];
  networks: DockerNetworkRead[];
  destroyed: { environment: number; labels: number; command: number; other: number; credentialNames: number };
  skipped: DockerNoteRead[];
  notes: DockerNoteRead[];
  /** Ports exposed but not published, counted and left out. */
  exposedOnly: number;
}

const splitLines = (s: string): string[] => (s === '' ? [] : s.split('\n'));
const DOCKER_DRIVERS = ['bridge', 'host', 'none', 'macvlan', 'ipvlan', 'overlay', 'other'] as const;

function readDockerReply(rows: FaceRow[]): DockerRead {
  const head = rows[0];
  if (!head || head.role !== FACES.FACE_DOCKER_HEAD) {
    throw new Error(`OP_DOCKER_READ reply: record 0 is not the FACE_DOCKER_HEAD (got role ${head?.role})`);
  }
  const s = head.strings;
  if (s[0] !== 'ps' && s[0] !== 'compose') throw new Error(`OP_DOCKER_READ reply: unknown source "${s[0]}"`);
  const out: DockerRead = {
    source: s[0],
    containers: [],
    networks: [],
    destroyed: {
      environment: parseCount(s[1], 'docker environment'),
      labels: parseCount(s[2], 'docker labels'),
      command: parseCount(s[3], 'docker command'),
      other: parseCount(s[4], 'docker other'),
      credentialNames: parseCount(s[5], 'docker credential names'),
    },
    skipped: [],
    notes: [],
    exposedOnly: parseCount(s[6], 'docker exposed'),
  };
  for (const row of rows.slice(1)) {
    const f = row.strings;
    if (row.role === FACES.FACE_DOCKER_NETWORK) {
      const driver = (DOCKER_DRIVERS as readonly string[]).includes(f[1]) ? (f[1] as DockerNetworkRead['driver']) : 'other';
      out.networks.push({ name: f[0], driver, driverAssumed: f[2] === '1', subnets: splitLines(f[3]), gateways: splitLines(f[4]) });
    } else if (row.role === FACES.FACE_DOCKER_CONTAINER) {
      const ports = splitLines(f[2]).map((p): DockerPortRead => {
        const [protocol, container, host, address] = p.split('\t');
        return {
          protocol: protocol === 'udp' || protocol === 'sctp' ? protocol : 'tcp',
          containerPort: parseCount(container, 'docker container port'),
          hostPort: host === '' ? null : parseCount(host, 'docker host port'),
          hostAddress: address === '' ? null : address,
        };
      });
      out.containers.push({ name: f[0], networks: splitLines(f[1]), ports });
    } else if (row.role === FACES.FACE_DOCKER_NOTE) {
      (f[0] === 'skipped' ? out.skipped : out.notes).push({ what: f[1], why: f[2] });
    } else {
      throw new Error(`OP_DOCKER_READ reply: unexpected role ${row.role} (${row.roleName ?? 'unknown'})`);
    }
  }
  return out;
}

/** One refusal of `OP_GUARD_CHECK`: which guard, on what, and what to tell the person. */
export interface GuardRefusal {
  /** Stable, kebab-case, named for the rule (`ssid-too-long`). */
  code: string;
  /** The node or edge id the change writes. */
  element: string;
  /** The field the value was set on; empty when the guard is on an edge as a whole. */
  field: string;
  /** Plain English. */
  words: string;
}

function readGuardReply(rows: FaceRow[]): GuardRefusal[] {
  return rows.map((row) => {
    if (row.role !== FACES.FACE_GUARD) {
      throw new Error(`OP_GUARD_CHECK reply: unexpected role ${row.role} (${row.roleName ?? 'unknown'})`);
    }
    const [code, element, field, words] = row.strings;
    return { code, element, field, words };
  });
}

function readChecksReply(rows: FaceRow[]): ChecksResult {
  const head = rows[0];
  if (!head || head.role !== FACES.FACE_CHECK_HEAD) {
    throw new Error(`OP_CHECKS reply: record 0 is not the FACE_CHECK_HEAD (got role ${head?.role})`);
  }
  const s = head.strings;
  return {
    refuse: parseCount(s[0], 'checks head refuse'),
    warn: parseCount(s[1], 'checks head warn'),
    idea: parseCount(s[2], 'checks head idea'),
    rulesLoaded: parseCount(s[3], 'checks head rules loaded'),
    loadFailed: s[4] === '1',
    unfinished: parseCount(s[5], 'checks head unfinished'),
    findings: readFindings(rows.slice(1), 'OP_CHECKS'),
  };
}

async function dictionariesFrom(
  source: DictionarySource,
): Promise<{ dictionaries: readonly PlatformDictionary[]; problem: string | null; design?: DesignEngines }> {
  if (source === 'none') return { dictionaries: [], problem: null };
  if (Array.isArray(source)) return { dictionaries: source, problem: null };
  try {
    if (typeof source === 'object' && 'design' in source) {
      const design = await fetchDesignEngines(source.design.organisationId, source.design.designId);
      return { dictionaries: design.dictionaries, problem: null, design };
    }
    return { dictionaries: (await fetchServedDictionaries()).dictionaries, problem: null };
  } catch (e) {
    return {
      dictionaries: [],
      problem: `The server's engines could not be loaded, so pasting is off: ${e instanceof Error ? e.message : String(e)}`,
    };
  }
}

export class Engine {
  private readonly wasm: EngineWasm;
  private trap: EngineTrap | null = null;

  private constructor(wasm: EngineWasm) {
    this.wasm = {
      call: (op, req) => {
        if (this.trap != null) throw new EngineTrap('the module trapped earlier and is discarded', this.trap);
        try {
          return wasm.call(op, req);
        } catch (e) {
          this.trap = new EngineTrap(e instanceof Error ? e.message : String(e), e);
          throw this.trap;
        }
      },
    };
  }

  /** The module trapped; this instance answers nothing more. */
  get trapped(): boolean {
    return this.trap != null;
  }

  /** The dictionaries this engine booted with: each platform, the engine and version it came from, and whether it
   * is the image's own (the floor). */
  dictionaries: readonly { platform: string; engine?: string; version?: number; floor?: boolean }[] = [];

  /** For a design's engine: each engine's version for that design, its pin and the upgrade offer. */
  designEngines: DesignEngines | null = null;

  /** Told the platform of every paste the module read, after it read it: a design pins the version it read with. */
  onRead: ((platform: string) => void) | null = null;

  private told(result: PasteResult): PasteResult {
    if (result.summary.platform !== '') this.onRead?.(result.summary.platform);
    return result;
  }

  /** Why the server's dictionaries did not load, when they did not. The engine still boots, so
   * a design still draws; a paste is refused by the module, and the paste sheet shows this. */
  dictionaryProblem: string | null = null;

  /** Load the module and hand it the dictionaries (ADR-0052 §1, ADR-0044 Phase 5). Defaults to
   * fetching the artefact `scripts/build-wasm.sh` stages and the dictionaries the server serves;
   * tests inject a `fileLoader` and the tree's dictionaries instead — one code path
   * (`wasm.ts`'s `loadWasm`), two loaders. */
  static async init(
    loadBytes: ByteLoader = fetchLoader(DEFAULT_MODULE_URL),
    source: DictionarySource = 'server',
  ): Promise<Engine> {
    const [wasm, served] = await Promise.all([loadWasm(loadBytes), dictionariesFrom(source)]);
    const engine = new Engine(wasm);
    engine.dictionaryProblem = served.problem;
    for (const dict of served.dictionaries) {
      const reply = wasm.call(OPCODES.OP_DICT, packDict(dict));
      if (reply.length !== 0) {
        const view = decodeReply(reply);
        if (view.kind === 'error') {
          throw new EngineError(view.error.code, `booting the ${dict.platform} dictionary: ${view.error.detail}`);
        }
        throw new Error(`OP_DICT for ${dict.platform} returned an unexpected non-empty, non-error reply`);
      }
    }
    engine.dictionaries = served.dictionaries.map((d) => ({ platform: d.platform, engine: d.engine, version: d.version, floor: d.floor }));
    engine.designEngines = served.design ?? null;
    return engine;
  }

  /** The raw call, exposed for opcodes this slice does not otherwise wrap
   * (`OP_INV_ROWS`, used by the parity tests to check a paste's secret is
   * absent from everywhere the page can reach afterwards, not only the paste
   * reply — `tests/paste.rs`'s own check). */
  call(op: number, req: Uint8Array): Uint8Array {
    return this.wasm.call(op, req);
  }

  private callFaces(op: number, req: Uint8Array): FaceRow[] {
    const reply = this.wasm.call(op, req);
    const view = decodeReply(reply);
    if (view.kind === 'error') {
      throw new EngineError(view.error.code, view.error.detail);
    }
    if (view.kind === 'empty') {
      return [];
    }
    return view.rows;
  }

  /** The module alone, without the dictionaries `init` hands it: enough for opcodes that need no
   * estate and no grammar, such as `OP_BARCODE`, and quicker to start on a phone. */
  static async forReading(loadBytes: ByteLoader = fetchLoader(DEFAULT_MODULE_URL)): Promise<Engine> {
    return new Engine(await loadWasm(loadBytes));
  }

  /** `OP_BARCODE` (VER-R, #400): a striped barcode read from one RGBA frame, as a canvas's
   * `getImageData` gives it, or null when nothing was read. A frame the module refuses (too large,
   * the wrong length) throws. */
  readBarcode(width: number, height: number, rgba: Uint8Array | Uint8ClampedArray): { format: string; text: string } | null {
    const head = new Uint8Array(9);
    const view = new DataView(head.buffer);
    view.setUint32(0, width, true);
    view.setUint32(4, height, true);
    head[8] = 1;
    const frame = concatBytes(head, new Uint8Array(rgba.buffer, rgba.byteOffset, rgba.byteLength));
    const rows = this.callFaces(OPCODES.OP_BARCODE, frame);
    if (rows.length === 0) return null;
    const row = rows[0];
    if (rows.length !== 1 || row.role !== FACES.FACE_BARCODE) {
      throw new Error('OP_BARCODE reply: not one FACE_BARCODE row');
    }
    return { format: row.strings[0], text: row.strings[1] };
  }

  /** `OP_VAULT_KDF` (ADR-0043 §6): the 32-byte key that seals a person's vault key, from their
   * passphrase and the 128-bit vault key on their Emergency Kit. Argon2id lives in the module, not
   * in JavaScript, so the browser and the RFC 9106 vector check run the same code. */
  vaultKdf(passphrase: Uint8Array, salt: Uint8Array, secret: Uint8Array, m: number, t: number, p: number): Uint8Array {
    const head = new Uint8Array(12);
    const view = new DataView(head.buffer);
    view.setUint32(0, m, true);
    view.setUint32(4, t, true);
    view.setUint32(8, p, true);
    const frame = concatBytes(head, lp(passphrase), lp(salt), lp(secret));
    const rows = this.callFaces(OPCODES.OP_VAULT_KDF, frame);
    const row = rows[0];
    if (rows.length !== 1 || row.role !== FACES.FACE_VAULT_KEY || !/^[0-9a-f]{64}$/.test(row.strings[0])) {
      throw new Error('OP_VAULT_KDF reply: not one FACE_VAULT_KEY row of 32 bytes');
    }
    return fromHex(row.strings[0]);
  }

  /** `OP_PASTE`: pasted text in, the redacted estate's summary out. */
  paste(text: string, confirm = false, now: number = Date.now(), platform?: PastePlatform): PasteResult {
    const nonce = crypto.getRandomValues(new Uint8Array(16));
    const frame = pasteFrame(text, confirm, now, nonce, platform);
    const rows = this.callFaces(OPCODES.OP_PASTE, frame);
    return this.told(readPasteReply(rows));
  }

  /** `OP_INV_ROWS`: one inventory kind's rows, undecoded — callers that only
   * need to scan the raw bytes (the canary checks) do not pay for a face
   * decode they are going to throw away. */
  invRowsRaw(kind: number): Uint8Array {
    return this.wasm.call(OPCODES.OP_INV_ROWS, new Uint8Array([kind]));
  }

  // --- ADR-0052 §4's two doors and one gesture -----------------------------
  //
  // Opcodes 28/29/30 are implemented on the Rust side (`fathom-wasm`): two
  // doors load the plain face into the module and export it back, and a
  // third pastes under a placed device.

  /** Door one: load a document's plain-face bytes into the module, so the
   * weld it holds is never reimplemented in JavaScript (ADR-0052 §4). */
  loadPlain(bytes: Uint8Array): void {
    const reply = this.wasm.call(OPCODES.OP_LOAD_PLAIN, bytes);
    if (reply.length === 0) {
      return;
    }
    const view = decodeReply(reply);
    if (view.kind === 'error') {
      throw new EngineError(view.error.code, view.error.detail);
    }
  }

  /** `OP_SYNC`: append the batches the module has not seen (`writeDelta`'s bytes). On success the
   * live node and edge counts the module now holds, for the caller to check against its document;
   * `null` on ERR_RESYNC, which leaves the module unchanged and means "send the whole design".
   * Any other refusal is a real fault and throws. */
  syncDelta(bytes: Uint8Array): { nodes: number; edges: number } | null {
    const reply = this.wasm.call(OPCODES.OP_SYNC, bytes);
    if (reply.length === 8) {
      const v = new DataView(reply.buffer, reply.byteOffset, 8);
      return { nodes: v.getUint32(0, true), edges: v.getUint32(4, true) };
    }
    const view = decodeReply(reply);
    if (view.kind === 'error') {
      if (view.error.code === ERRORS.ERR_RESYNC) return null;
      throw new EngineError(view.error.code, view.error.detail);
    }
    throw new EngineError(0, 'OP_SYNC answered something that is neither counts nor an error');
  }

  /** Door two: export the module's held estate as plain-face bytes — the
   * mirror of `loadPlain`, so every save carries what the gate let through.
   * The reply is the plain-face bytes THEMSELVES on success, not an FDLT
   * record, so a refusal can only be told apart by attempting the FDLT
   * decode and treating anything that fails it as the plain payload rather
   * than a protocol fault. */
  exportPlain(): Uint8Array {
    const reply = this.wasm.call(OPCODES.OP_EXPORT_PLAIN, new Uint8Array(0));
    if (reply.length === 0) {
      return reply;
    }
    try {
      const view = decodeReply(reply);
      if (view.kind === 'error') {
        throw new EngineError(view.error.code, view.error.detail);
      }
    } catch (e) {
      if (e instanceof EngineError) {
        throw e;
      }
      // Did not decode as FDLT at all: this is the plain-face payload, not a
      // protocol fault, and falls through to be returned below.
    }
    return reply;
  }

  /** Door three: paste under a placed device — the human answer ADR-0010
   * asks for, since choosing the faceplate is choosing the device. Frame:
   * the same 25-byte clock/entropy/confirm prefix `pasteFrame` builds, then a
   * u16-length-prefixed device display id, then the pasted text
   * (`shell.rs::paste_into`'s `PREFIX = 27` reads the length as two bytes at
   * offset 25). */
  pasteInto(
    deviceId: string,
    text: string,
    confirm = false,
    now: number = Date.now(),
    platform?: PastePlatform,
  ): PasteResult {
    const nonce = crypto.getRandomValues(new Uint8Array(16));
    const prefix = pasteFrame('', confirm, now, nonce, platform).slice(0, 25);
    const encoder = new TextEncoder();
    const idBytes = encoder.encode(deviceId);
    const idLen = new Uint8Array(2);
    new DataView(idLen.buffer).setUint16(0, idBytes.length, true);
    const textBytes = encoder.encode(text);
    const frame = new Uint8Array(prefix.length + idLen.length + idBytes.length + textBytes.length);
    frame.set(prefix, 0);
    frame.set(idLen, prefix.length);
    frame.set(idBytes, prefix.length + idLen.length);
    frame.set(textBytes, prefix.length + idLen.length + idBytes.length);
    const rows = this.callFaces(OPCODES.OP_PASTE_INTO, frame);
    return this.told(readPasteReply(rows));
  }

  /** `OP_REDACT_TEXT` (ADR-0053 §6): the gate alone, for a pasted note — the
   * same framing, lexing, shaping and redaction a captured configuration
   * passes through, stopped before binding; this door never writes the
   * graph (`shell.rs::redact_text`'s own doc). Request is the raw UTF-8
   * text, undecoded, no clock/entropy/confirm prefix — unlike `paste`,
   * nothing here ever mints an id, so there is nothing host-supplied to
   * carry. Reply is one `FACE_CAPTURE` row (the gated text) followed by
   * zero or more `FACE_DROP` rows (`protocol.rs`'s `RedactReply`); the
   * client writes the note with the returned text, never the original. */
  redactText(text: string): { text: string; drops: DropRow[] } {
    const rows = this.callFaces(OPCODES.OP_REDACT_TEXT, new TextEncoder().encode(text));
    const head = rows[0];
    if (!head || head.role !== FACES.FACE_CAPTURE) {
      throw new Error(`OP_REDACT_TEXT reply: record 0 is not the FACE_CAPTURE row (got role ${head?.role})`);
    }
    const drops: DropRow[] = [];
    for (const row of rows.slice(1)) {
      if (row.role !== FACES.FACE_DROP) {
        throw new Error(`OP_REDACT_TEXT reply: unexpected role ${row.role} (${row.roleName ?? 'unknown'})`);
      }
      drops.push({
        ordinal: parseCount(row.strings[0], 'drop ordinal'),
        markerStart: parseCount(row.strings[1], 'drop marker start'),
        markerEnd: parseCount(row.strings[2], 'drop marker end'),
        label: row.strings[3],
        detectors: row.strings[4],
      });
    }
    return { text: head.strings[0], drops };
  }

  /** `OP_INSIDE`: the zoom ladder's stop beyond the faceplate (UI-SPEC "Zoom
   * is one continuous camera"). Request is the raw UTF-8 display id, no
   * framing (`shell.rs::node_request` reads the whole request buffer as the
   * id string, the same convention `OP_ELEMENT`/`OP_EQUIPMENT` already use).
   * A display id that names nothing is `ERR_NO_ELEMENT`, surfaced as the
   * usual `EngineError` by `callFaces`; a live element that is not a
   * `Device` is the reply's own empty state, not an error
   * (`tests/inside.rs`'s `a_live_non_device_comes_back_empty`) and decoded
   * to `EMPTY_INSIDE` above rather than thrown. */
  inside(deviceId: string): InsideFaces {
    const req = new TextEncoder().encode(deviceId);
    const rows = this.callFaces(OPCODES.OP_INSIDE, req);
    return readInsideReply(rows);
  }

  /** `OP_TRACE`: one flow's path. `flow` is `{ protocol, port }` (6 is TCP, 17 UDP), or omitted. `table` is
   * the routing table picked on the Routing lens (`default` or a VRF's name): it settles a start device's
   * table where the design does not. A trace that stops short still returns; `stopped` says why. */
  trace(from: string, to: string, flow?: { protocol: number; port: number }, table?: string): TraceResult {
    const lines = `${from}\n${to}\n${flow ? `${flow.protocol} ${flow.port}` : ''}`;
    const req = new TextEncoder().encode(table ? `${lines}\n${table}` : lines);
    return readTraceReply(this.callFaces(OPCODES.OP_TRACE, req));
  }

  /** `OP_CHECKS`: the standing findings over the estate the module holds (`Mirror.load` puts it there). */
  checks(): ChecksResult {
    return readChecksReply(this.callFaces(OPCODES.OP_CHECKS, new Uint8Array(0)));
  }

  /** `OP_CHECK_GESTURE`, a cable: the findings it would cause. Zero rows is go ahead. Never writes. */
  checkCable(near: CableEnd, far: CableEnd, media = ''): CheckFinding[] {
    return readFindings(this.callFaces(OPCODES.OP_CHECK_GESTURE, cableGestureFrame(near, far, media)), 'OP_CHECK_GESTURE');
  }

  /** `OP_PLAN_PREVIEW`: what the plan's steps still to do would add, in order. Never writes. */
  planPreview(planId: string): PlanStepPreview[] {
    return readPlanReply(this.callFaces(OPCODES.OP_PLAN_PREVIEW, new TextEncoder().encode(planId)));
  }

  /** `OP_WORK_CLASHES` on a plan: other open work on its devices at an overlapping time. Never writes. */
  workClashes(planId: string, held: readonly HeldThing[] = []): PlanClashes {
    const frame = held.length > 0 ? workFrame(2, planId, held) : workFrame(0, planId);
    return readClashesReply(this.callFaces(OPCODES.OP_WORK_CLASHES, frame));
  }

  /** `OP_WORK_CLASHES` on a device (or a port on it): the plans under way there. Never writes. */
  runningOn(deviceId: string): RunningHere[] {
    return readRunningReply(this.callFaces(OPCODES.OP_WORK_CLASHES, workFrame(1, deviceId)));
  }

  /** `OP_DOCKER_READ` (MOD-8): `docker ps --format json` lines or a compose file read into containers, networks
   * and published ports. The Rust reader keeps names, ports and networks and destroys the rest unread; it needs no
   * design and writes nothing. Throws an `EngineError` for text that is neither shape. */
  dockerRead(text: string): DockerRead {
    return readDockerReply(this.callFaces(OPCODES.OP_DOCKER_READ, new TextEncoder().encode(text)));
  }

  /** `OP_GUARD_CHECK`: every refusal the Rust guards make of a proposed change (a `fathom-change 1`
   * document, `writeChange`'s bytes), none when no guard objects. Writes nothing. Throws an `EngineError`
   * for bytes that are not a change. */
  guardCheck(change: Uint8Array): GuardRefusal[] {
    return readGuardReply(this.callFaces(OPCODES.OP_GUARD_CHECK, change));
  }

  /** `OP_CHECK_GESTURE`, a field edit: `key` is a field key id from the registry. */
  checkFieldEdit(key: number, displayId: string, value: string): CheckFinding[] {
    return readFindings(this.callFaces(OPCODES.OP_CHECK_GESTURE, fieldGestureFrame(key, displayId, value)), 'OP_CHECK_GESTURE');
  }
}

export { ERRORS };
export type { CableEnd };
