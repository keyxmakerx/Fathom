// An AI's ideas for the organisation's IP plan (MOD-3, sign-off r-model-gaps-build, pick A,
// 2026-12-11). The plan is kept beside the designs (ADR-0083), so these ideas belong to the
// organisation, not one design; the AI ideas panel shows them under every design. Accepting one
// makes the record on the server, as the accepter, with every IP plan check run again; dismissing
// keeps nothing the AI wrote.

import { body } from './fieldDefinitions';
import { signedFetch } from './signedFetch';

/** The plan kinds an AI may suggest, as the store spells them. */
export type PlanIdeaKind = 'prefix' | 'range' | 'address' | 'reservation' | 'vlan' | 'asn';

export interface PlanIdea {
  id: string;
  key: string;
  owner: string;
  ownerName: string;
  kind: PlanIdeaKind;
  folder: string | null;
  /** The record's fields as the store keeps them: every scalar as its text. Empty once dismissed. */
  fields: Record<string, unknown>;
  why: string;
  state: 'open' | 'accepted' | 'dismissed';
  decidedBy: string | null;
  /** The record an accepted idea made. */
  record: string | null;
  createdAt: number;
  decidedAt: number | null;
  version: number;
}

const KINDS: readonly PlanIdeaKind[] = ['prefix', 'range', 'address', 'reservation', 'vlan', 'asn'];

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
    folder: str(o.folder),
    fields: o.fields as Record<string, unknown>,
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

/** One line for the idea: what it adds, in the words the IP plan uses. */
export function planIdeaHeadline(idea: Pick<PlanIdea, 'kind' | 'fields'>): string {
  const f = idea.fields;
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
  }
}

/** Fields that name another record or a folder by id, shown by name or left out. */
const BY_ID = new Set(['vrf', 'group', 'vlan', 'folder', 'nat_outside', 'parent']);

/** The rest of the idea's fields, in plain words, for under the headline. */
export function planIdeaDetails(idea: Pick<PlanIdea, 'kind' | 'fields'>): string[] {
  const f = idea.fields;
  const out: string[] = [];
  const status = text(f.status);
  if (status) out.push(`Status ${status}`);
  if (text(f.role)) out.push(`Role ${text(f.role)}`);
  if (f.is_pool === true || f.is_pool === 'true') out.push('A pool');
  if (text(f.dns_name)) out.push(`DNS name ${text(f.dns_name)}`);
  if (text(f.meant_for)) out.push(`For ${text(f.meant_for)}`);
  if (text(f.ends)) out.push(`Held until ${text(f.ends)}`);
  if (text(f.reason)) out.push(`Reason: ${text(f.reason)}`);
  if (text(f.note)) out.push(`Note: ${text(f.note)}`);
  for (const k of Object.keys(f)) {
    if (BY_ID.has(k) && text(f[k])) {
      out.push(k === 'folder' ? 'In a folder' : `Names a ${k === 'vrf' ? 'VRF' : k === 'group' ? 'VLAN group' : k.replace('_', ' ')} on the plan`);
    }
  }
  return out;
}
