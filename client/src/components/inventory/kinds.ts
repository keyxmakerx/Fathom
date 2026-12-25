// The Inventory table's row and column model, one set per kind (ADR-0062). Pure: no React, no
// save. A row is a flat bag of display text plus the ids an edit needs; an edit goes through
// `applyEditorChange`, `tagObject` or `setFieldValues`, so the table writes the same changes the
// canvas editor does (ADR-0046: one editor).

import { applyEditorChange } from '../design/applyChange';
import { addRack } from '../../document/emptyDesign';
import { pinOnCanvas } from '../racks/canvasSpots';
import { foldFrom } from '../../document/freeform';
import { createSketchDevice } from '../../document/commands';
import type { CatalogueModel } from '../../api/catalogue';
import { SHEATH_VALUES, OWNERSHIP_VALUES } from '../../document/cables';
import { DEVICE_ROLES } from '../../document/edit';
import { FIELD_TYPE_LABEL, fieldsOf, listFieldDefs, setFieldValues, type FieldDefView, type FieldFor, type FieldSet, type FieldType } from '../../document/fields';
import { edgesIn, edgesOut, findNode, parseNodeId, readChassisFields, readDeviceFields, readPhysicalPortFields, readPowerSupplyFields, type Document } from '../../document/model';
import { opticOf, slotPath, type CardView, type Optic } from '../../document/cards';
import { tagObject, tagsOf, untagObject } from '../../document/tags';
import { CONDITION_LABEL, conditionOf, missingSinceOf, readCondition } from '../../document/stock';
import { isoDayNumber } from './query';
import { STATE_WORD, deviceFirmware, listTargets, stateOf } from '../../document/firmware';
import type { SubnetRow, VlanRow } from '../../document/networks-derive';
import { vlanLabel, type PrefixRow, type VlanKindRow } from '../../document/ipam';
import type { CableEnd, ClosetView, Selection } from '../drawing/contract';
import { ABSENT, UNNAMED_HOSTNAME } from '../drawing/contract';
import type { Lens } from '../shell/lens';
import { headRoom } from './headRoom';
import { formatLastChange, groupDeviceRows, whereText, type DeviceRow } from './rows';
import type { Place, PlaceIndex } from './placeIndex';
import type { FacetSpec } from './rowQuery';
import { rackDevices } from '../../document/view';

export type Kind = 'devices' | 'ports' | 'parts' | 'racks' | 'cables' | 'networks' | 'prefixes' | 'vlans' | 'addresses' | 'models' | 'firmware' | 'passwords' | 'issues' | 'docs' | 'maintenance' | 'tags' | 'counts' | 'unsorted' | 'everywhere';
/** The side list's kinds in quiet groups. Issues has its own body. */
export const KIND_GROUPS: ReadonlyArray<ReadonlyArray<{ key: Kind; label: string }>> = [
  [
    { key: 'devices', label: 'Devices' },
    { key: 'ports', label: 'Ports' },
    { key: 'parts', label: 'Parts' },
    { key: 'racks', label: 'Racks' },
    { key: 'cables', label: 'Cables' },
    { key: 'models', label: 'Models' },
    // Sign-offs r111: every tag in the design, where one is renamed or deleted. Its own body.
    { key: 'tags', label: 'Tags' },
  ],
  [
    { key: 'networks', label: 'Networks' },
    { key: 'prefixes', label: 'Prefixes' },
    { key: 'vlans', label: 'VLANs' },
    { key: 'addresses', label: 'Addresses' },
  ],
  [
    { key: 'firmware', label: 'Firmware' },
    { key: 'passwords', label: 'Passwords' },
    { key: 'issues', label: 'Issues' },
    // #375: the design's docs and maintenance plans, as tables; a row opens the doc or the plan where it lives.
    { key: 'docs', label: 'Docs' },
    { key: 'maintenance', label: 'Maintenance' },
    // ADR-0094: counts from Verify, waiting for someone with Draw to review. Its own body.
    { key: 'counts', label: 'Counts' },
    // ADR-0094 decision 10: things received on a phone, or found by a count, waiting to be sorted. Its own body.
    { key: 'unsorted', label: 'Unsorted' },
  ],
  // ADR-0079: every design this person may open, from the server's estate index.
  [{ key: 'everywhere', label: 'Every site' }],
];
export const KINDS: ReadonlyArray<{ key: Kind; label: string }> = KIND_GROUPS.flat();
export const isKind = (s: string): s is Kind => KINDS.some((k) => k.key === s);

const ONE: Partial<Record<Kind, string>> = {
  devices: 'device',
  ports: 'port',
  parts: 'part',
  racks: 'rack',
  cables: 'cable',
  models: 'model',
  networks: 'network',
  prefixes: 'prefix',
  vlans: 'VLAN',
  addresses: 'address',
  passwords: 'password',
  issues: 'issue',
  tags: 'tag',
  docs: 'doc',
  maintenance: 'plan',
};
/** A kind's word for many where its label is not one ("Maintenance" lists plans). */
const MANY: Partial<Record<Kind, string>> = { maintenance: 'plans' };

/** A kind's word in running text, for n rows: "1 device", "3 VLANs", "No VLANs yet". */
export function kindNoun(kind: Kind, n = 2): string {
  const label = KINDS.find((k) => k.key === kind)?.label ?? kind;
  const many = MANY[kind] ?? (/^[A-Z]{2}/.test(label) ? label : label.toLowerCase());
  return n === 1 ? (ONE[kind] ?? many) : many;
}

/** The field kind a table kind's rows take; networks and addresses take none here. */
export const FIELD_FOR_KIND: Partial<Record<Kind, FieldFor>> = {
  devices: 'device',
  racks: 'rack',
  cables: 'cable',
  ports: 'port',
};

export type CellType = 'text' | 'select' | FieldType | 'tags' | 'bar';

export interface Column {
  /** A core key, `tags`, or `field:<defId>`. */
  key: string;
  label: string;
  width: number;
  editable: boolean;
  type: CellType;
  options?: readonly string[];
  defId?: string;
}

export interface InvRow {
  key: string;
  /** What the page opens: `EditorFor`'s own selection. Null for a row with no editor page. */
  selection: Selection | null;
  /** The node tags, fields and notes hang off. */
  ownerId: string | null;
  cells: Readonly<Record<string, string>>;
  tags: readonly string[];
  /** Ids a core edit needs. */
  ids: { deviceId?: string; chassisId?: string; rackId?: string; cableId?: string; part?: PartRef };
  /** Words for the page header. */
  title: string;
  /** Numbers to sort a column by when its text sorts badly (a prefix, a fill). */
  sort?: Readonly<Record<string, number>>;
  /** 0..1 for a `bar` column. */
  meter?: Readonly<Record<string, number>>;
  /** A Device-row's name, for jumping to it from an address. */
  deviceNodeId?: string;
  /** Numbers for the query language where the cell is words ("5 of 42U"). */
  nums?: Readonly<Record<string, number>>;
  /** Extra values the query language can ask about that no column shows (a cable's far end). */
  facets?: Readonly<Record<string, readonly string[]>>;
  /** Where the row is (a cable has two ends). Undefined for kinds that have no place; empty when unplaced. */
  places?: readonly Place[];
  /** A few words beside the row's name, such as "Not found" (ADR-0110), with more on hover. */
  mark?: { words: string; title: string };
}

/** ADR-0110: what a fitted row says about its "not found since" mark, and what the filter line can ask. */
function missingBits(doc: Document, id: string): { facets: Record<string, string[]>; nums: Record<string, number>; mark?: InvRow['mark'] } {
  const since = missingSinceOf(doc, id);
  if (since === null) return { facets: { state: ['fitted'], missing: [''] }, nums: {} };
  const day = isoDayNumber(since);
  return {
    facets: { state: ['missing'], missing: [since] },
    nums: day === null ? {} : { missing: day },
    mark: { words: 'Not found', title: `Not found since ${since}` },
  };
}

const missingFacets: FacetSpec[] = [
  { key: 'state', label: 'State', hint: 'missing: marked not found; fitted: in place' },
  { key: 'missing', label: 'Not found since', date: true },
];

const siteRoomRack: FacetSpec[] = [
  { key: 'site', label: 'Site' },
  { key: 'row', label: 'Row' },
  { key: 'rack', label: 'Rack' },
];

/** What the filter line can ask about beyond the columns. */
export const FACETS: Partial<Record<Kind, readonly FacetSpec[]>> = {
  devices: [...siteRoomRack, { key: 'u', label: 'Unit', numeric: true }, ...missingFacets],
  parts: missingFacets,
  ports: [...siteRoomRack, { key: 'role', label: 'What the device is' }, { key: 'connected', label: 'Connected' }],
  racks: [siteRoomRack[0]!, siteRoomRack[1]!],
  cables: [
    { key: 'site', label: 'Site at either end' },
    { key: 'row', label: 'Row at either end' },
    { key: 'rack', label: 'Rack at either end' },
    { key: 'role', label: 'What either end is' },
    { key: 'device', label: 'Device at either end' },
    { key: 'a.device', label: 'One end: device' },
    { key: 'a.port', label: 'One end: port' },
    { key: 'a.role', label: 'One end: what it is' },
    { key: 'a.rack', label: 'One end: rack' },
    { key: 'a.site', label: 'One end: site' },
    { key: 'b.device', label: 'Other end: device' },
    { key: 'b.port', label: 'Other end: port' },
    { key: 'b.role', label: 'Other end: what it is' },
    { key: 'b.rack', label: 'Other end: rack' },
    { key: 'b.site', label: 'Other end: site' },
  ],
  // #375: a doc or a plan stands where the things it is about stand.
  docs: siteRoomRack,
  maintenance: [
    { key: 'state', label: 'State', hint: 'open: still to run (planned or doing); over: recorded or called off' },
    { key: 'total', label: 'Steps in all', numeric: true },
    ...siteRoomRack,
  ],
};

/** Smaller questions a column's menu offers beyond its own values: facets about the same thing. */
export const COLUMN_ASKS: Partial<Record<Kind, Readonly<Record<string, readonly string[]>>>> = {
  devices: { where: ['site', 'row', 'rack', 'u'] },
  ports: { device: ['role', 'site', 'rack'], cable: ['connected'] },
  cables: {
    endA: ['a.site', 'a.rack', 'a.role', 'a.device', 'a.port'],
    endB: ['b.site', 'b.rack', 'b.role', 'b.device', 'b.port'],
  },
};

/** The facets every placed row answers: site, row and rack of each place. */
export function placeFacets(places: readonly Place[]): Record<string, string[]> {
  const uniq = (xs: string[]) => [...new Set(xs)];
  return {
    site: uniq(places.map((p) => p.site)),
    row: uniq(places.map((p) => p.row)),
    rack: uniq(places.map((p) => p.rack)),
  };
}

// ---------------------------------------------------------------------------
// Columns

/** `width` is the least the column takes; it grows to whatever its head needs to show in full. */
const core = (key: string, label: string, width: number, extra: Partial<Column> = {}): Column => ({
  key,
  label,
  width: Math.max(width, headRoom(label)),
  editable: false,
  type: 'text',
  ...extra,
});

const TAGS_COLUMN: Column = { key: 'tags', label: 'Tags', width: 160, editable: true, type: 'tags' };

const CORE_COLUMNS: Record<Kind, readonly Column[]> = {
  devices: [
    core('name', 'Name', 150, { editable: true }),
    core('model', 'Model', 130),
    core('role', 'Role', 110, { editable: true, type: 'select', options: DEVICE_ROLES }),
    core('mgmt', 'Mgmt address', 130, { editable: true }),
    // ADR-0080 decision 11: Termix's view, filled in the browser; only listed when Termix is set here.
    core('termix', 'In Termix', 100),
    core('serial', 'Serial', 110, { editable: true }),
    core('condition', 'Condition', 110, { editable: true, type: 'select', options: Object.values(CONDITION_LABEL) }),
    core('version', 'Running', 110),
    core('firmware', 'Firmware', 130),
    core('where', 'Where', 150),
    core('ports', 'Ports', 80),
    core('power', 'Power', 90),
    core('inlets', 'Inlets', 150),
    core('cables', 'Cables', 130),
    core('lastChange', 'Last change', 110),
    // ADR-0094 decision 7: from accepted counts, on the server; filled in by `withVerified`, never written to the design.
    core('verified', 'Last verified', 170, { type: 'date' }),
  ],
  racks: [
    core('name', 'Name', 150, { editable: true }),
    core('height', 'Height (U)', 90, { editable: true }),
    core('row', 'Row', 90, { editable: true }),
    core('bay', 'Bay', 70, { editable: true }),
    core('used', 'Used', 100),
    core('devices', 'Devices', 80),
    core('free', 'Free', 80),
    core('verified', 'Last verified', 170, { type: 'date' }),
  ],
  cables: [
    core('name', 'Label', 140, { editable: true }),
    core('kind', 'Kind', 80),
    core('media', 'Media', 90),
    core('sheath', 'Sheath', 100, { editable: true, type: 'select', options: SHEATH_VALUES }),
    core('length', 'Length (m)', 90, { editable: true }),
    core('ownership', 'Ownership', 100, { editable: true, type: 'select', options: OWNERSHIP_VALUES }),
    core('endA', 'End A', 170),
    core('endB', 'End B', 170),
  ],
  ports: [
    core('name', 'Port', 110),
    core('device', 'Device', 140),
    core('connector', 'Connector', 100),
    core('service', 'Service', 100),
    core('face', 'Face', 70),
    core('uplink', 'Uplink', 70),
    core('cable', 'Cable to', 190),
    core('mac', 'MAC', 140, { editable: true }),
  ],
  parts: [
    core('part', 'Part', 150),
    core('kind', 'Kind', 100),
    core('device', 'Device', 140),
    core('in', 'In', 150),
    core('model', 'Model or part no.', 140, { editable: true }),
    core('serial', 'Serial', 130, { editable: true }),
    core('where', 'Where', 150),
  ],
  networks: [],
  issues: [],
  docs: [
    core('title', 'Doc', 200),
    core('kind', 'Kind', 110),
    core('about', 'About', 170),
    core('linksto', 'Links to', 200),
    core('on', 'On', 90),
    core('files', 'Files', 70, { type: 'number' }),
    core('links', 'Links', 70, { type: 'number' }),
    core('changed', 'Last changed', 120, { type: 'date' }),
  ],
  maintenance: [
    core('title', 'Plan', 200),
    core('state', 'State', 100),
    core('window', 'Window', 190, { type: 'date' }),
    core('steps', 'Steps done', 100, { type: 'number' }),
    core('assigned', 'Assigned to', 140),
    core('clashes', 'Clashes', 90, { type: 'number' }),
  ],
  tags: [],
  firmware: [],
  passwords: [],
  counts: [],
  unsorted: [],
  everywhere: [],
  models: [
    core('model', 'Model', 170),
    core('platform', 'Platform', 110),
    core('version', 'Chosen version', 160),
    core('devices', 'Devices', 100),
    core('behind', 'Behind', 100),
    core('held', 'Held', 90),
  ],
  prefixes: [
    core('prefix', 'Prefix', 150),
    core('vlan', 'VLAN', 130),
    core('site', 'Site', 120),
    core('used', 'Used', 200, { type: 'bar' }),
    core('gateway', 'Gateway', 190),
  ],
  vlans: [
    core('vlan', 'VLAN', 80),
    core('label', 'Name', 140),
    core('prefixes', 'Prefixes', 180),
    core('site', 'Site', 120),
    core('devices', 'Devices', 220),
    core('members', 'Members', 90),
  ],
  addresses: [
    core('address', 'Address', 150),
    core('interface', 'Interface', 120),
    core('device', 'Device', 140),
    core('subnet', 'Subnet', 140),
  ],
};

/** Which core columns show before anyone chooses; a lens only moves the device defaults. */
export function defaultColumnKeys(kind: Kind, lens: Lens): string[] {
  if (kind === 'devices') {
    const middle = lens === 'cables' ? 'cables' : lens === 'power' ? 'inlets' : 'ports';
    return ['name', 'model', 'where', middle, 'power', 'termix', 'tags', 'lastChange'].filter((k) => !(k === 'power' && lens === 'power'));
  }
  if (kind === 'racks') return ['name', 'height', 'row', 'bay', 'used', 'devices', 'tags'];
  if (kind === 'cables') return ['name', 'kind', 'sheath', 'length', 'endA', 'endB', 'tags'];
  if (kind === 'ports') return ['name', 'device', 'connector', 'face', 'cable', 'tags'];
  if (kind === 'parts') return ['part', 'kind', 'device', 'in', 'model', 'serial', 'where'];
  if (kind === 'addresses') return ['address', 'interface', 'device', 'subnet'];
  if (kind === 'prefixes') return ['prefix', 'vlan', 'site', 'used', 'gateway'];
  if (kind === 'vlans') return ['vlan', 'label', 'prefixes', 'site', 'devices', 'members'];
  if (kind === 'models') return ['model', 'platform', 'version', 'devices', 'behind', 'held'];
  if (kind === 'docs') return ['title', 'kind', 'about', 'linksto', 'changed'];
  if (kind === 'maintenance') return ['title', 'state', 'window', 'steps', 'assigned', 'clashes'];
  return [];
}

/** Every column the kind can show: core, tags, then one per custom field. */
export function allColumns(kind: Kind, defs: readonly FieldDefView[]): Column[] {
  const cols: Column[] = [...CORE_COLUMNS[kind]];
  if (kind === 'parts' || kind === 'addresses' || kind === 'networks' || kind === 'prefixes' || kind === 'vlans' || kind === 'models' || kind === 'firmware' || kind === 'docs' || kind === 'maintenance') return cols;
  cols.push(TAGS_COLUMN);
  const fieldFor = FIELD_FOR_KIND[kind];
  if (fieldFor) {
    for (const def of listFieldDefs(defs, fieldFor)) {
      cols.push({
        key: `field:${def.id}`,
        label: def.name,
        width: Math.max(def.type === 'text' ? 140 : 100, headRoom(def.name)),
        editable: true,
        type: def.type === 'choice' ? 'select' : def.type,
        options: def.type === 'choice' ? def.choices : undefined,
        defId: def.id,
      });
    }
  }
  return cols;
}

export { FIELD_TYPE_LABEL };

// ---------------------------------------------------------------------------
// Rows

function withExtras(doc: Document, kind: Kind, ownerId: string | null, cells: Record<string, string>, defs: readonly FieldDefView[]): { cells: Record<string, string>; tags: string[] } {
  const tags: string[] = [];
  if (ownerId) {
    for (const t of tagsOf(doc, ownerId)) tags.push(t.name);
    const fieldFor = FIELD_FOR_KIND[kind];
    if (fieldFor) {
      for (const f of fieldsOf(doc, ownerId, defs)) {
        if (!f.removed) cells[`field:${f.def.id}`] = f.value ?? '';
      }
    }
  }
  cells.tags = tags.join(', ');
  return { cells, tags };
}

function deviceInfo(doc: Document, chassisId: string): { deviceId: string; hostname: string; role: string; mgmt: string; serial: string } {
  const has = edgesIn(doc, chassisId, 'HasChassis')[0];
  const deviceNode = has ? findNode(doc, has.from) : undefined;
  const dev = deviceNode ? readDeviceFields(deviceNode) : undefined;
  const str = (key: string): string => {
    const e = deviceNode?.fields[key];
    return e && e.presence === 'set' && typeof e.value === 'string' ? e.value : '';
  };
  const chassisNode = findNode(doc, chassisId);
  const ch = chassisNode ? readChassisFields(chassisNode) : undefined;
  return {
    deviceId: has?.from ?? '',
    // A unit of an HA pair (#444) carries its own hostname; one chassis goes by its device's.
    hostname: ch?.hostname || (dev?.hostname ?? ''),
    role: str('Device.role'),
    mgmt: str('Device.management_address'),
    serial: ch?.serial ?? '',
  };
}

const conditionWords = (doc: Document, chassisId: string): string => {
  const c = conditionOf(doc, chassisId);
  return c === null ? '' : CONDITION_LABEL[c];
};

export function deviceRows(doc: Document, view: ClosetView, defs: readonly FieldDefView[] = [], idx?: PlaceIndex): InvRow[] {
  const out: InvRow[] = [];
  const targets = listTargets(doc);
  for (const group of groupDeviceRows(view, doc)) {
    for (const r of group.rows as DeviceRow[]) {
      const chassisId = r.selection.id;
      const info = deviceInfo(doc, chassisId);
      const ownerId = info.deviceId || null;
      const fw = info.deviceId ? deviceFirmware(doc, info.deviceId) : null;
      const modelTarget = fw ? (fw.models.map((m) => targets.find((t) => t.model === m)).find((t) => t !== undefined) ?? null) : null;
      // A device with no model target is measured against its own chosen version (schema 0.31).
      const fwTarget = modelTarget ?? (fw && fw.ownTarget !== '' ? { version: fw.ownTarget, platform: '' } : null);
      const cells: Record<string, string> = {
        name: info.hostname,
        model: r.model === ABSENT ? '' : r.model,
        role: info.role,
        mgmt: info.mgmt,
        serial: info.serial,
        condition: conditionWords(doc, chassisId),
        version: fw?.osVersion ?? '',
        firmware: fw && (fw.models.length > 0 || fw.ownTarget !== '') ? STATE_WORD[stateOf(fw, fwTarget)] : '',
        where: r.where === ABSENT ? '' : r.where,
        ports: r.ports === ABSENT ? '' : r.ports,
        power: r.power === ABSENT ? '' : r.power,
        inlets: r.inletStates === ABSENT ? '' : r.inletStates,
        cables: r.cablesByKind === ABSENT ? '' : r.cablesByKind,
        lastChange: r.lastChangeMs != null ? formatLastChange(r.lastChangeMs) : '',
      };
      const { tags } = withExtras(doc, 'devices', ownerId, cells, defs);
      const place = idx?.hosts.get(chassisId);
      const places = idx ? (place ? [place] : []) : undefined;
      const gone = missingBits(doc, chassisId);
      out.push({
        places,
        facets: { ...(places ? placeFacets(places) : {}), ...gone.facets },
        nums: { ...(place?.u != null ? { u: place.u } : {}), ...gone.nums },
        mark: gone.mark,
        key: `${r.selection.kind}:${chassisId}`,
        selection: r.selection,
        ownerId,
        cells,
        tags,
        ids: { deviceId: info.deviceId, chassisId },
        title: info.hostname || (r.name === ABSENT ? 'unnamed' : r.name),
        deviceNodeId: info.deviceId,
      });
    }
  }
  return out;
}

export function rackRows(doc: Document, view: ClosetView, defs: readonly FieldDefView[] = [], idx?: PlaceIndex): InvRow[] {
  return view.racks.map((rack) => {
    const used = rack.chassis.reduce((n, c) => n + c.heightU, 0) + rack.shelves.reduce((n, s) => n + s.heightU, 0);
    const free = rack.freeRuns.reduce((n, r) => n + (r.toU - r.fromU + 1), 0);
    const cells: Record<string, string> = {
      name: rack.label,
      height: String(rack.heightU),
      row: rack.row ?? '',
      bay: rack.bay != null ? String(rack.bay) : '',
      used: `${used} of ${rack.heightU}U`,
      devices: String(rackDevices(rack).length),
      free: `${free}U`,
    };
    const { tags } = withExtras(doc, 'racks', rack.id, cells, defs);
    const place = idx?.racks.get(rack.id);
    return {
      places: idx ? (place ? [place] : []) : undefined,
      facets: place ? placeFacets([place]) : undefined,
      nums: { used, free, devices: rackDevices(rack).length, height: rack.heightU, ...(rack.bay != null ? { bay: rack.bay } : {}) },
      key: `rack:${rack.id}`,
      selection: { kind: 'rack', id: rack.id },
      ownerId: rack.id,
      cells,
      tags,
      ids: { rackId: rack.id },
      title: rack.label,
    };
  });
}

/** A cable end in words: "host · port", the same words the canvas editor uses. */
export function endTextOf(idx: PlaceIndex, end: CableEnd): string {
  if ('outside' in end) return end.label || ABSENT;
  const p = idx.portById.get(end.portId);
  if (!p) return ABSENT;
  const host = p.hostKind === 'chassis' || p.hostKind === 'unplaced' ? p.hostName || UNNAMED_HOSTNAME : p.hostName || ABSENT;
  return `${host} · ${p.label || ABSENT}`;
}

export function cableRows(doc: Document, view: ClosetView, idx: PlaceIndex, defs: readonly FieldDefView[] = []): InvRow[] {
  return view.cables.map((cable) => {
    const cells: Record<string, string> = {
      name: cable.label ?? '',
      kind: cable.kind,
      media: cable.media || '',
      sheath: cable.sheath ?? '',
      length: cable.lengthM != null ? String(cable.lengthM) : '',
      ownership: cable.ownership ?? '',
      endA: cable.ends[0] ? endTextOf(idx, cable.ends[0]) : '',
      endB: cable.ends[1] ? endTextOf(idx, cable.ends[1]) : '',
    };
    const { tags } = withExtras(doc, 'cables', cable.id, cells, defs);
    const ends = cable.ends.map((e) => ('portId' in e ? idx.portById.get(e.portId) : undefined));
    const places = ends.flatMap((p) => (p?.place ? [p.place] : []));
    const facets: Record<string, string[]> = { ...placeFacets(places) };
    const sides = ['a', 'b'] as const;
    const both = (f: (p: NonNullable<(typeof ends)[number]>) => string): string[] => [...new Set(ends.flatMap((p) => (p ? [f(p)] : [])))];
    facets.device = both((p) => p.hostName);
    facets.role = both((p) => p.role);
    sides.forEach((side, i) => {
      const p = ends[i];
      facets[`${side}.device`] = [p?.hostName ?? ''];
      facets[`${side}.port`] = [p?.label ?? ''];
      facets[`${side}.role`] = [p?.role ?? ''];
      facets[`${side}.rack`] = [p?.place?.rack ?? ''];
      facets[`${side}.site`] = [p?.place?.site ?? ''];
    });
    return {
      places,
      facets,
      nums: cable.lengthM != null ? { length: cable.lengthM } : undefined,
      key: `cable:${cable.id}`,
      selection: { kind: 'cable', id: cable.id },
      ownerId: cable.id,
      cells,
      tags,
      ids: { cableId: cable.id },
      title: cable.label || `${cells.endA || ABSENT} to ${cells.endB || ABSENT}`,
    };
  });
}

export function portRows(doc: Document, view: ClosetView, idx: PlaceIndex, defs: readonly FieldDefView[] = []): InvRow[] {
  const cableById = new Map(view.cables.map((c) => [c.id, c]));
  return idx.ports.map((port) => {
    let cableTo = '';
    if (port.cableId) {
      const cable = cableById.get(port.cableId);
      const far = cable?.ends.find((e) => !('portId' in e) || e.portId !== port.id);
      cableTo = far ? endTextOf(idx, far) : '';
    }
    const device = port.hostKind === 'chassis' || port.hostKind === 'unplaced' ? port.hostName || UNNAMED_HOSTNAME : port.hostName;
    const cells: Record<string, string> = {
      name: port.label,
      device,
      connector: port.connector,
      service: port.service ?? '',
      face: port.face,
      uplink: port.uplink ? 'yes' : 'no',
      cable: cableTo,
    };
    const node = findNode(doc, port.id);
    const mac = node ? readPhysicalPortFields(node).mac : undefined;
    if (mac !== undefined) cells.mac = mac;
    const { tags } = withExtras(doc, 'ports', port.id, cells, defs);
    const places = port.place ? [port.place] : [];
    return {
      places,
      facets: { ...placeFacets(places), role: [port.role], connected: [port.cableId ? 'yes' : 'no'] },
      key: `port:${port.id}`,
      selection: { kind: 'port', id: port.id },
      ownerId: port.id,
      cells,
      tags,
      ids: {},
      title: `${device} · ${port.label}`,
    };
  });
}

/** What a Parts row is, so an edit can find it: a card, a swappable power supply, or the optic in a port. */
export type PartRef = { kind: 'card'; id: string } | { kind: 'supply'; id: string } | { kind: 'optic'; id: string; optic: Optic };

export const PART_KIND_WORD: Readonly<Record<PartRef['kind'], string>> = { card: 'Card', supply: 'Power supply', optic: 'Optic' };

/**
 * Every part fitted in the design (r35): cards and sub-cards with their slot, swappable power supplies
 * with theirs, and every optic in a cage. A card or supply opens its device; an optic opens its port.
 * An empty cage is not a part and is not listed.
 */
export function partRows(doc: Document, view: ClosetView, idx: PlaceIndex): InvRow[] {
  const out: InvRow[] = [];
  const chassis = [...view.rows.flatMap((r) => r.racks.flatMap((k) => rackDevices(k))), ...view.unplaced];
  const whereOf = (place: Place | null | undefined) =>
    place ? [place.site, place.rack, place.u != null ? `U${place.u}` : ''].filter(Boolean).join(' · ') : '';
  for (const c of chassis) {
    const device = c.hostname || UNNAMED_HOSTNAME;
    const place = idx.hosts.get(c.id) ?? null;
    const places = place ? [place] : [];
    const walk = (cards: readonly CardView[]) => {
      for (const card of cards) {
        const cells = {
          part: card.name ?? card.model ?? `Card in slot ${card.slot}`,
          kind: PART_KIND_WORD.card,
          device,
          in: slotPath(doc, card.id),
          model: card.model ?? '',
          serial: card.serial ?? '',
          where: whereOf(place),
        };
        const gone = missingBits(doc, card.id);
        out.push({
          mark: gone.mark,
          nums: gone.nums,
          key: `part:${card.id}`,
          selection: { kind: 'chassis', id: c.id },
          ownerId: card.id,
          cells,
          tags: [],
          ids: { chassisId: c.id, part: { kind: 'card', id: card.id } },
          title: `${device} · ${cells.in}`,
          places,
          facets: { ...placeFacets(places), ...gone.facets },
        });
        walk(card.cards);
      }
    };
    walk(c.cards ?? []);
    for (const e of edgesOut(doc, c.id, 'FittedIn')) {
      const supply = findNode(doc, e.to);
      if (!supply || supply.absentSince !== undefined) continue;
      const f = readPowerSupplyFields(supply);
      const cells = {
        part: f.model ?? `Power supply ${f.slot ?? ''}`.trim(),
        kind: PART_KIND_WORD.supply,
        device,
        in: f.slot ? `PSU slot ${f.slot}` : 'PSU slot',
        model: f.model ?? '',
        serial: f.serial ?? '',
        where: whereOf(place),
      };
      const gone = missingBits(doc, supply.id);
      out.push({
        mark: gone.mark,
        nums: gone.nums,
        key: `part:${supply.id}`,
        selection: { kind: 'chassis', id: c.id },
        ownerId: supply.id,
        cells,
        tags: [],
        ids: { chassisId: c.id, part: { kind: 'supply', id: supply.id } },
        title: `${device} · ${cells.in}`,
        places,
        facets: { ...placeFacets(places), ...gone.facets },
      });
    }
  }
  for (const port of idx.ports) {
    const node = findNode(doc, port.id);
    const optic = node ? opticOf(node) : undefined;
    if (!optic) continue;
    const device = port.hostKind === 'chassis' || port.hostKind === 'unplaced' ? port.hostName || UNNAMED_HOSTNAME : port.hostName;
    const cells = {
      part: [optic.type, optic.vendor].filter(Boolean).join(' · ') || 'Optic',
      kind: PART_KIND_WORD.optic,
      device,
      in: port.label,
      model: optic.part ?? '',
      serial: optic.serial ?? '',
      where: whereOf(port.place),
    };
    const places = port.place ? [port.place] : [];
    out.push({
      key: `part:optic:${port.id}`,
      selection: { kind: 'port', id: port.id },
      ownerId: port.id,
      cells,
      tags: [],
      ids: { part: { kind: 'optic', id: port.id, optic } },
      title: `${device} · ${port.label} optic`,
      places,
      // An optic has no mark of its own: a count notes it instead.
      facets: { ...placeFacets(places), state: ['fitted'], missing: [''] },
    });
  }
  return out;
}

/** Every address on a device. An address on a VLAN's member is listed under that VLAN's row by the
 * derivation, not under a subnet row, so both are read here; without the VLAN rows a design whose
 * addresses all sit in VLANs (the sample home lab) listed none. */
export function addressRows(
  doc: Document,
  subnets: readonly SubnetRow[],
  deviceLabel: (deviceNodeId: string) => string,
  vlans: readonly Pick<VlanRow, 'cidr' | 'members'>[] = [],
): InvRow[] {
  const out: InvRow[] = [];
  const seen = new Set<string>();
  for (const subnet of subnets) {
    for (const m of subnet.members) {
      seen.add(`${m.unitId}|${m.address}`);
      out.push({
        key: `address:${m.addressNodeId}`,
        selection: null,
        ownerId: null,
        cells: { address: m.address, interface: m.interfaceLabel, device: deviceLabel(m.deviceId), subnet: subnet.prefix },
        tags: [],
        ids: {},
        title: m.address,
        deviceNodeId: m.deviceId,
      });
    }
  }
  for (const vlan of vlans) {
    for (const m of vlan.members) {
      if (m.address == null || m.address === '' || m.container != null) continue;
      const k = `${m.unitId}|${m.address}`;
      if (seen.has(k)) continue;
      seen.add(k);
      out.push({
        key: `address:${m.unitId}:${m.address}`,
        selection: null,
        ownerId: null,
        cells: { address: m.address, interface: m.interfaceLabel, device: deviceLabel(m.deviceId), subnet: vlan.cidr ?? '' },
        tags: [],
        ids: {},
        title: m.address,
        deviceNodeId: m.deviceId,
      });
    }
  }
  void doc;
  return out;
}

/** A prefix or VLAN is where its devices are; with none placed it belongs to no site and is never filtered out. */
function sitePlaces(sites: readonly string[]): Place[] | undefined {
  return sites.length ? sites.map((site) => ({ site, row: '', rack: '', rackId: '', u: null })) : undefined;
}

/** Prefix rows: derived from the addresses on devices, read-only here (typing writes to a device). */
export function prefixRows(rows: readonly PrefixRow[]): InvRow[] {
  return rows.map((p) => ({
    key: p.key,
    selection: null,
    ownerId: null,
    cells: {
      prefix: p.prefix,
      vlan: p.vlan ? vlanLabel(p.vlan) : '',
      site: p.sites.join(', '),
      used: p.readable ? `${p.used}/${p.total}` : 'IPv6, not read',
      gateway: p.gateway ? `${p.gateway.address} ${p.gateway.deviceName}` : '',
    },
    tags: [],
    ids: {},
    places: sitePlaces(p.sites),
    title: p.prefix,
    sort: { prefix: p.range ? p.range.base * 33 + p.range.len : Number.MAX_SAFE_INTEGER, used: p.readable && p.total > 0 ? p.used / p.total : -1 },
    meter: p.readable && p.total > 0 ? { used: p.used / p.total } : undefined,
  }));
}

export function vlanKindRows(rows: readonly VlanKindRow[]): InvRow[] {
  return rows.map((v) => ({
    key: v.key,
    selection: null,
    ownerId: null,
    cells: {
      vlan: String(v.vlanId),
      label: v.name ?? '',
      prefixes: v.prefixes.join(', '),
      site: v.sites.join(', '),
      devices: v.deviceNames.join(', '),
      members: String(v.members.length),
    },
    tags: [],
    ids: {},
    places: sitePlaces(v.sites),
    title: v.name ? `VLAN ${v.vlanId} · ${v.name}` : `VLAN ${v.vlanId}`,
    sort: { vlan: v.vlanId, members: v.members.length },
  }));
}

// ---------------------------------------------------------------------------
// Edits

export class CellRefusal extends Error {}

export interface EditContext {
  catalogue: readonly CatalogueModel[];
  actor?: string;
  defs: readonly FieldDefView[];
}

export interface CellEdit {
  row: InvRow;
  col: Column;
  value: string;
}

function coreChange(kind: Kind, row: InvRow, colKey: string, value: string): import('../drawing/contract').EditorChange {
  const v = value.trim() === '' ? null : value.trim();
  const refuse = (): never => {
    throw new CellRefusal('That column cannot be edited here.');
  };
  if (kind === 'devices') {
    const deviceId = row.ids.deviceId;
    if (!deviceId) return refuse();
    if (colKey === 'name') return { kind: 'device', id: deviceId, field: 'hostname', value: v };
    if (colKey === 'role') return { kind: 'device', id: deviceId, field: 'role', value: v };
    if (colKey === 'mgmt') return { kind: 'device', id: deviceId, field: 'management_address', value: v };
    if (colKey === 'serial' && row.ids.chassisId) return { kind: 'chassis', id: row.ids.chassisId, field: 'serial', value: v };
    if (colKey === 'condition' && row.ids.chassisId) {
      const condition = v === null ? null : readCondition(v);
      if (condition === undefined) throw new CellRefusal('A condition is New, Refurbished or Used.');
      return { kind: 'chassis-condition', id: row.ids.chassisId, value: condition };
    }
  } else if (kind === 'racks' && row.ids.rackId) {
    if (colKey === 'name') return { kind: 'rack', id: row.ids.rackId, field: 'label', value: v };
    if (colKey === 'row') return { kind: 'rack', id: row.ids.rackId, field: 'row', value: v };
    if (colKey === 'bay') return { kind: 'rack', id: row.ids.rackId, field: 'bay', value: v };
    if (colKey === 'height') {
      const n = Number(v);
      if (v === null || !Number.isInteger(n)) throw new CellRefusal('A rack height must be a whole number of units.');
      return { kind: 'rack-height', id: row.ids.rackId, heightU: n };
    }
  } else if (kind === 'ports' && row.selection?.kind === 'port') {
    if (colKey === 'mac') return { kind: 'port', id: row.selection.id, field: 'mac', value: v };
  } else if (kind === 'parts' && row.ids.part && (colKey === 'serial' || colKey === 'model')) {
    const part = row.ids.part;
    if (part.kind === 'card') return { kind: 'card', id: part.id, field: colKey, value: v };
    if (part.kind === 'supply') return { kind: 'supply', id: part.id, field: colKey, value: v };
    const optic: Optic = { ...part.optic };
    const key = colKey === 'model' ? 'part' : 'serial';
    if (v === null) delete optic[key];
    else optic[key] = v;
    return { kind: 'optic', portId: part.id, optic };
  } else if (kind === 'cables' && row.ids.cableId) {
    const field = colKey === 'name' ? 'label' : colKey === 'sheath' ? 'sheath' : colKey === 'length' ? 'length_m' : colKey === 'ownership' ? 'ownership' : null;
    if (field) return { kind: 'cable', id: row.ids.cableId, field, value: v };
  }
  return refuse();
}

function tagNames(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of text.split(',')) {
    const name = raw.trim().replace(/\s+/g, ' ');
    if (name && !seen.has(name.toLowerCase())) {
      seen.add(name.toLowerCase());
      out.push(name);
    }
  }
  return out;
}

/**
 * Applies edits one after another to a working document. Custom-field edits are collected into one
 * batch. A refused edit is skipped and named; nothing it would have written is written.
 */
export function applyCellEdits(
  doc: Document,
  kind: Kind,
  edits: readonly CellEdit[],
  ctx: EditContext,
): { doc: Document; refused: string[]; changed: number } {
  const opts = ctx.actor ? { actor: ctx.actor } : undefined;
  let working = doc;
  const refused: string[] = [];
  const fieldSets: FieldSet[] = [];
  let changed = 0;
  const say = (row: InvRow, col: Column, e: unknown) =>
    refused.push(`${row.title || 'row'} · ${col.label}: ${e instanceof Error ? e.message : 'refused'}`);

  for (const { row, col, value } of edits) {
    try {
      if (col.type === 'tags') {
        if (!row.ownerId) throw new CellRefusal('This row takes no tags.');
        const want = tagNames(value);
        const have = tagsOf(working, row.ownerId);
        const wantKeys = new Set(want.map((w) => w.toLowerCase()));
        for (const chip of have) {
          if (!wantKeys.has(chip.name.toLowerCase())) working = untagObject(working, row.ownerId, chip.tagId, opts);
        }
        const haveKeys = new Set(have.map((h) => h.name.toLowerCase()));
        for (const name of want) if (!haveKeys.has(name.toLowerCase())) working = tagObject(working, row.ownerId, name, opts);
        changed += 1;
      } else if (col.defId) {
        if (!row.ownerId) throw new CellRefusal('This row takes no fields.');
        fieldSets.push({ ownerId: row.ownerId, defId: col.defId, raw: value });
        changed += 1;
      } else {
        working = applyEditorChange(working, coreChange(kind, row, col.key, value), ctx.catalogue, opts).doc;
        changed += 1;
      }
    } catch (e) {
      say(row, col, e);
    }
  }
  if (fieldSets.length > 0) {
    // Validate each separately so one bad value does not sink the rest.
    const good: FieldSet[] = [];
    for (const s of fieldSets) {
      try {
        setFieldValues(working, [s], ctx.defs, opts);
        good.push(s);
      } catch (e) {
        const edit = edits.find((x) => x.row.ownerId === s.ownerId && x.col.defId === s.defId);
        if (edit) say(edit.row, edit.col, e);
        changed -= 1;
      }
    }
    if (good.length > 0) working = setFieldValues(working, good, ctx.defs, opts);
  }
  return { doc: working, refused, changed };
}

export { whereText };

// ---------------------------------------------------------------------------
// Adding by name

/** Kinds a row can be added to by name alone; cables are drawn and interfaces come with devices. */
export const CAN_ADD: ReadonlySet<Kind> = new Set<Kind>(['devices', 'racks']);

/** Adds a device (on the canvas, in no rack, no ports yet) or a rack with only a name. Throws on a refused name. */
export function addThing(
  doc: Document,
  kind: Kind,
  name: string,
  premisesId: string | null,
  ctx: EditContext,
): { doc: Document; row: InvRow } {
  const opts = ctx.actor ? { actor: ctx.actor } : undefined;
  const clean = name.trim();
  if (clean === '') throw new CellRefusal('Give it a name.');
  const before = new Set(doc.nodes.map((n) => n.id));
  if (kind === 'devices') {
    const made = createSketchDevice(doc, { hostname: clean, ...opts });
    const added = made.nodes.filter((n) => !before.has(n.id));
    const deviceId = added.find((n) => parseNodeId(n.id).kind === 'Device')?.id ?? '';
    const chassisId = added.find((n) => parseNodeId(n.id).kind === 'Chassis')?.id ?? '';
    // Not in a rack yet, but drawn: it stands on the canvas beside the racks until someone places it.
    const next = foldFrom(pinOnCanvas(made, [chassisId], opts), doc.batches.length);
    return {
      doc: next,
      row: {
        key: `chassis:${chassisId}`,
        selection: { kind: 'chassis', id: chassisId },
        ownerId: deviceId,
        cells: { name: clean },
        tags: [],
        ids: { deviceId, chassisId },
        title: clean,
        deviceNodeId: deviceId,
      },
    };
  }
  if (kind === 'racks') {
    const made = addRack(doc, premisesId, { label: clean, heightU: 42, ...opts });
    return {
      doc: made.doc,
      row: {
        key: `rack:${made.rackId}`,
        selection: { kind: 'rack', id: made.rackId },
        ownerId: made.rackId,
        cells: { name: clean },
        tags: [],
        ids: { rackId: made.rackId },
        title: clean,
      },
    };
  }
  throw new CellRefusal('This kind is not added by name.');
}

export interface HistoryLine {
  label: string;
  who: string;
  when: number;
}

const PROV_BY_ID = new WeakMap<Document['provenance'], Map<string, Document['provenance'][number]>>();
/** The provenance list by id, built once per list: a page asks for it on every render, and at estate size the
 * list holds tens of thousands of records. */
function provenanceById(list: Document['provenance']): Map<string, Document['provenance'][number]> {
  let m = PROV_BY_ID.get(list);
  if (!m) PROV_BY_ID.set(list, (m = new Map(list.map((p) => [p.id, p]))));
  return m;
}

/** Batches that touched any of `ids`, newest first. */
export function historyOf(doc: Document, ids: readonly string[], limit = 100): HistoryLine[] {
  const want = new Set(ids);
  const prov = provenanceById(doc.provenance);
  const out: HistoryLine[] = [];
  for (let i = doc.batches.length - 1; i >= 0 && out.length < limit; i -= 1) {
    const b = doc.batches[i]!;
    let hit = false;
    let who = '';
    let when = 0;
    for (const op of b.ops) {
      const touched =
        op.type === 'add_node' ? [op.node] : op.type === 'add_edge' ? [op.from, op.to] : [op.element];
      if (!touched.some((t) => want.has(t))) continue;
      hit = true;
      if (op.type === 'tombstone' || op.type === 'revive') {
        who = op.by;
        when = op.at;
      } else {
        const rec = prov.get(op.prov);
        who = rec?.assertedBy ?? '';
        when = rec?.assertedAt ?? 0;
      }
      break;
    }
    if (hit) out.push({ label: b.label, who, when });
  }
  return out;
}
