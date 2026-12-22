// An AI's ideas for the organisation's IP plan (MOD-3, sign-off r-model-gaps-build, pick A,
// 2026-12-11). The plan is kept beside the designs (ADR-0083), so these ideas belong to the
// organisation, not one design; the AI ideas panel shows them under every design. Accepting one
// makes the record on the server, as the accepter, with every IP plan check run again; dismissing
// keeps nothing the AI wrote.

import { body } from './fieldDefinitions';
import { signedFetch } from './signedFetch';

/** The plan kinds an AI may suggest, as the store spells them. */
export type PlanIdeaKind = 'prefix' | 'range' | 'address' | 'reservation' | 'vlan' | 'asn' | 'vlan_group';

/** What accepting an idea does: make a record, rewrite some fields of one, or delete one. */
export type PlanIdeaAction = 'add' | 'change' | 'release';

/** One thing that still uses what a release would remove. */
export interface PlanIdeaUse {
  /** `record` (another plan record) or `device` (a device drawn in a design). */
  what: 'record' | 'device';
  label: string;
  how: string;
  detail: string;
}

export interface PlanIdea {
  id: string;
  key: string;
  owner: string;
  ownerName: string;
  kind: PlanIdeaKind;
  action: PlanIdeaAction;
  /** A change or release: the record it is about, and what it was called when the AI looked. */
  target: string | null;
  targetLabel: string;
  folder: string | null;
  /** An add: the record's fields as the store keeps them (every scalar as its text). A change:
   * only the fields it sets (`null` clears one). Empty once dismissed. */
  fields: Record<string, unknown>;
  /** What the record held, when the AI looked: the fields a change names, or all of them for a release. */
  before: Record<string, unknown>;
  /** A label the AI gave ideas it sent together. */
  group: string;
  /** The record has moved on, or is gone, since the AI read it: accepting is refused. */
  stale: boolean;
  /** What a release would leave behind. */
  uses: PlanIdeaUse[];
  /** A VLAN group idea the person looking is not a Steward for: a Steward makes groups, so they
   * cannot accept it. */
  needsSteward: boolean;
  why: string;
  state: 'open' | 'accepted' | 'dismissed';
  decidedBy: string | null;
  /** The record an accepted idea made. */
  record: string | null;
  createdAt: number;
  decidedAt: number | null;
  version: number;
}

const KINDS: readonly PlanIdeaKind[] = ['prefix', 'range', 'address', 'reservation', 'vlan', 'asn', 'vlan_group'];

const path = (organisationId: string, rest = ''): string => `/organisations/${encodeURIComponent(organisationId)}/ipam/ideas${rest}`;

function parseJson(bytes: Uint8Array): unknown {
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw new Error('malformed IP plan idea response: body is not JSON');
  }
}

const str = (v: unknown): string | null => (typeof v === 'string' ? v : null);
const num = (v: unknown): number | null => (typeof v === 'number' ? v : null);

function parseUse(raw: unknown): PlanIdeaUse {
  const u = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>;
  return { what: u.what === 'device' ? 'device' : 'record', label: str(u.label) ?? '', how: str(u.how) ?? '', detail: str(u.detail) ?? '' };
}

export function parsePlanIdea(raw: unknown): PlanIdea {
  const o = raw as Record<string, unknown>;
  const kind = str(o.kind);
  const state = str(o.state);
  if (
    typeof o !== 'object' ||
    o === null ||
    typeof o.id !== 'string' ||
    !KINDS.includes(kind as PlanIdeaKind) ||
    (state !== 'open' && state !== 'accepted' && state !== 'dismissed') ||
    typeof o.fields !== 'object' ||
    o.fields === null ||
    typeof o.version !== 'number'
  ) {
    throw new Error('malformed IP plan idea');
  }
  return {
    id: o.id,
    key: str(o.key) ?? '',
    owner: str(o.owner) ?? '',
    ownerName: str(o.ownerName) ?? '',
    kind: kind as PlanIdeaKind,
    action: o.action === 'change' || o.action === 'release' ? o.action : 'add',
    target: str(o.target),
    targetLabel: str(o.label) ?? '',
    folder: str(o.folder),
    fields: o.fields as Record<string, unknown>,
    before: typeof o.before === 'object' && o.before !== null ? (o.before as Record<string, unknown>) : {},
    group: str(o.group) ?? '',
    stale: o.stale === true,
    uses: Array.isArray(o.uses) ? o.uses.map(parseUse) : [],
    needsSteward: o.needsSteward === true,
    why: str(o.why) ?? '',
    state,
    decidedBy: str(o.decidedBy),
    record: str(o.record),
    createdAt: num(o.createdAt) ?? 0,
    decidedAt: num(o.decidedAt),
    version: o.version,
  };
}

/** The ideas for the plan this person may see: in a folder they may read. */
export async function fetchPlanIdeas(organisationId: string): Promise<PlanIdea[]> {
  const o = parseJson(await signedFetch('POST', path(organisationId), body({}))) as { ideas?: unknown };
  if (!Array.isArray(o.ideas)) throw new Error('malformed IP plan idea list');
  return o.ideas.map(parsePlanIdea);
}

export async function decidePlanIdea(organisationId: string, idea: Pick<PlanIdea, 'id' | 'version'>, verb: 'accept' | 'dismiss'): Promise<PlanIdea> {
  const o = parseJson(await signedFetch('POST', path(organisationId, `/${verb}`), body({ id: idea.id, version: idea.version }))) as { idea?: unknown };
  return parsePlanIdea(o.idea);
}

const text = (v: unknown): string => (typeof v === 'string' ? v : typeof v === 'number' || typeof v === 'boolean' ? String(v) : '');

const KIND_WORD: Record<PlanIdeaKind, string> = {
  prefix: 'prefix',
  range: 'range',
  address: 'address',
  reservation: 'reservation',
  vlan: 'VLAN',
  asn: 'AS',
  vlan_group: 'VLAN group',
};

/** One line for the idea: what it adds, changes or releases, in the words the IP plan uses. */
export function planIdeaHeadline(idea: Pick<PlanIdea, 'kind' | 'fields'> & Partial<Pick<PlanIdea, 'action' | 'targetLabel'>>): string {
  const f = idea.fields;
  if (idea.action === 'change') return `Change the ${KIND_WORD[idea.kind]} ${idea.targetLabel ?? ''}`.trim();
  if (idea.action === 'release') return idea.kind === 'reservation' ? `Release the reservation ${idea.targetLabel ?? ''}`.trim() : `Remove the ${KIND_WORD[idea.kind]} ${idea.targetLabel ?? ''}`.trim();
  switch (idea.kind) {
    case 'prefix':
      return `Add the prefix ${text(f.prefix)}`;
    case 'range':
      return `Add the range ${text(f.range)}`;
    case 'address':
      return `Add the address ${text(f.address)}`;
    case 'reservation': {
      const what = text(f.prefix) || text(f.range) || text(f.address);
      return what ? `Reserve ${what}` : 'Add a reservation';
    }
    case 'vlan':
      return `Add VLAN ${text(f.vid)}${text(f.name) ? ` “${text(f.name)}”` : ''}`;
    case 'asn':
      return `Add AS ${text(f.asn)}`;
    case 'vlan_group':
      return `Add the VLAN group ${text(f.name)}`.trim();
  }
}

/** The words the store's field names carry on a card. */
const FIELD_WORDS: Record<string, string> = {
  prefix: 'Network',
  range: 'Range',
  address: 'Address',
  vid: 'VLAN number',
  vlan: 'VLAN',
  vrf: 'VRF',
  group: 'VLAN group',
  status: 'Status',
  role: 'Purpose',
  note: 'Note',
  reason: 'Reason',
  ends: 'Held until',
  dns_name: 'DNS name',
  meant_for: 'Meant for',
  name: 'Name',
  is_pool: 'A pool',
  mark_utilised: 'Marked used',
  populated: 'Populated',
  asn: 'AS number',
  nat_outside: 'NAT outside',
  parent: 'Parent',
};

export const fieldWord = (name: string): string => FIELD_WORDS[name] ?? name.replace(/_/g, ' ');

/** One field of a change, as the card shows it: what it held, what it will hold. */
export interface PlanIdeaDiffRow {
  field: string;
  label: string;
  before: string;
  after: string;
}

/** The before and after of each field a change sets, in the order the AI named them. A field
 * cleared reads as an empty "after". A release has no after: every field it removes is a "before". */
export function planIdeaDiff(idea: Pick<PlanIdea, 'action' | 'fields' | 'before'>): PlanIdeaDiffRow[] {
  if (idea.action === 'release') {
    return Object.keys(idea.before).map((k) => ({ field: k, label: fieldWord(k), before: text(idea.before[k]), after: '' }));
  }
  if (idea.action !== 'change') return [];
  return Object.keys(idea.fields).map((k) => ({ field: k, label: fieldWord(k), before: text(idea.before[k]), after: text(idea.fields[k]) }));
}

/** What a VLAN idea writes in `group` to name a VLAN group idea that is still waiting. */
const GROUP_IDEA = 'idea:';

/** Fields that name another record or a folder by id, shown by name or left out. */
const BY_ID = new Set(['vrf', 'group', 'vlan', 'folder', 'nat_outside', 'parent']);

/** The rest of the idea's fields, in plain words, for under the headline. */
export function planIdeaDetails(idea: Pick<PlanIdea, 'kind' | 'fields'>): string[] {
  const f = idea.fields;
  const out: string[] = [];
  const status = text(f.status);
  if (text(f.name) && (idea.kind === 'prefix' || idea.kind === 'range')) out.push(`Name ${text(f.name)}`);
  if (idea.kind === 'vlan_group' && Array.isArray(f.vid_ranges)) out.push(`VLAN numbers ${f.vid_ranges.map(text).filter(Boolean).join(', ').replace(/-/g, '–')}`);
  if (status) out.push(`Status ${status}`);
  if (text(f.role)) out.push(`Role ${text(f.role)}`);
  if (f.is_pool === true || f.is_pool === 'true') out.push('A pool');
  if (text(f.dns_name)) out.push(`DNS name ${text(f.dns_name)}`);
  if (text(f.meant_for)) out.push(`For ${text(f.meant_for)}`);
  if (text(f.ends)) out.push(`Held until ${text(f.ends)}`);
  if (text(f.reason)) out.push(`Reason: ${text(f.reason)}`);
  if (text(f.note)) out.push(`Note: ${text(f.note)}`);
  for (const k of Object.keys(f)) {
    if (k === 'group' && text(f[k]).startsWith(GROUP_IDEA)) {
      out.push(`In the VLAN group ${text(f[k]).slice(GROUP_IDEA.length)}, made with it`);
    } else if (BY_ID.has(k) && text(f[k])) {
      out.push(k === 'folder' ? 'In a folder' : `Names a ${k === 'vrf' ? 'VRF' : k === 'group' ? 'VLAN group' : k.replace('_', ' ')} on the plan`);
    }
  }
  return out;
}

/** What accepting several ideas at once says of each: it applies, or what stops it. */
export type BatchState = 'ok' | 'stale' | 'refused' | 'clash' | 'changed';

export interface BatchLine {
  id: string;
  state: BatchState;
  why: string;
  /** The other ideas in the batch it clashes with. */
  clashesWith: string[];
}

export interface BatchReport {
  /** Everything was applied. Never true unless every idea was ok and the person confirmed. */
  applied: boolean;
  ok: boolean;
  items: BatchLine[];
  ideas: PlanIdea[];
}

const BATCH_STATES: readonly BatchState[] = ['ok', 'stale', 'refused', 'clash', 'changed'];

/** The devices drawn in designs this person may open that still sit inside what each of the
 * waiting releases would remove, for all of them in one request (the server reads every device
 * once). An id missing from the answer has none. Throws if the answer cannot be had. */
export async function fetchIdeaDevices(organisationId: string, ids: readonly string[]): Promise<Record<string, PlanIdeaUse[]>> {
  const o = parseJson(await signedFetch('POST', path(organisationId, '/devices'), body({ ids: ids.slice(0, 50) }))) as Record<string, unknown>;
  const raw = o.devices;
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) throw new Error('malformed devices answer');
  const out: Record<string, PlanIdeaUse[]> = {};
  for (const [id, list] of Object.entries(raw)) out[id] = Array.isArray(list) ? list.map(parseUse) : [];
  return out;
}

/** The most ideas one batch takes; the server refuses more. */
export const MAX_BATCH = 50;

/** Accept several ideas at once, all or nothing (or, with `dismiss`, dismiss them all). Without `confirm` the server runs it all and
 * rolls it back: what each idea would do, and which ones stop it. */
export async function decidePlanIdeas(organisationId: string, ideas: ReadonlyArray<Pick<PlanIdea, 'id' | 'version'>>, confirm: boolean, dismiss = false): Promise<BatchReport> {
  const items = ideas.map((i) => ({ id: i.id, version: i.version }));
  const o = parseJson(await signedFetch('POST', path(organisationId, '/batch'), body(dismiss ? { items, confirm, dismiss } : { items, confirm }))) as Record<string, unknown>;
  if (!Array.isArray(o.items) || typeof o.ok !== 'boolean' || typeof o.applied !== 'boolean') throw new Error('malformed batch answer');
  return {
    applied: o.applied,
    ok: o.ok,
    items: o.items.map((raw) => {
      const l = raw as Record<string, unknown>;
      const state = BATCH_STATES.find((st) => st === l.state);
      if (typeof l.id !== 'string' || !state) throw new Error('malformed batch answer');
      return { id: l.id, state, why: str(l.why) ?? '', clashesWith: Array.isArray(l.clashesWith) ? l.clashesWith.filter((c): c is string => typeof c === 'string') : [] };
    }),
    ideas: Array.isArray(o.ideas) ? o.ideas.map(parsePlanIdea) : [],
  };
}
