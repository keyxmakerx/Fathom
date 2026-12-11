// Inventory views shared with the organisation (INV-1, migration 0105), or with one design (d48, 0200). One list per organisation,
// each view sealed under the organisation content key. Bodies are canonical JSON, as every
// organisation route takes (`fieldDefinitions.ts`'s `body`).

import type { SortKey } from '../components/inventory/listState';
import { body } from './fieldDefinitions';
import { signedFetch } from './signedFetch';

export interface ServerView {
  id: string;
  name: string;
  kind: string;
  q: string;
  sorts: SortKey[];
  createdBy: string;
  /** The caller may rename or remove it (its maker, or a Steward). The server decides again on acting. */
  mayChange: boolean;
  /** The design it is shared with; absent for the organisation's list. */
  design?: string;
}

const base = (organisationId: string): string => `/organisations/${encodeURIComponent(organisationId)}/shared-views`;
const designBase = (organisationId: string, designId: string): string =>
  `/organisations/${encodeURIComponent(organisationId)}/designs/${encodeURIComponent(designId)}/shared-views`;

function parse(bytes: Uint8Array): unknown {
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw new Error('malformed shared-view response: body is not JSON');
  }
}

function parseSorts(raw: unknown): SortKey[] {
  if (!Array.isArray(raw)) return [];
  return raw.flatMap((s) => {
    const o = (s ?? {}) as Record<string, unknown>;
    return typeof o.key === 'string' && (o.dir === 'asc' || o.dir === 'desc') ? [{ key: o.key, dir: o.dir }] : [];
  });
}

export function parseView(raw: unknown): ServerView {
  const o = (raw ?? {}) as Record<string, unknown>;
  if (typeof o.id !== 'string' || typeof o.name !== 'string' || typeof o.kind !== 'string' || typeof o.q !== 'string') {
    throw new Error('malformed shared view in the response');
  }
  return {
    id: o.id,
    name: o.name,
    kind: o.kind,
    q: o.q,
    sorts: parseSorts(o.sorts),
    createdBy: typeof o.createdBy === 'string' ? o.createdBy : '',
    mayChange: o.mayChange === true,
    ...(typeof o.design === 'string' ? { design: o.design } : {}),
  };
}

export async function fetchSharedViews(organisationId: string): Promise<ServerView[]> {
  const list = parse(await signedFetch('GET', base(organisationId)));
  if (!Array.isArray(list)) throw new Error('malformed shared-view list');
  return list.map(parseView);
}

/** The views shared with one design: anyone who may read the design sees them. */
export async function fetchDesignSharedViews(organisationId: string, designId: string): Promise<ServerView[]> {
  const list = parse(await signedFetch('GET', designBase(organisationId, designId)));
  if (!Array.isArray(list)) throw new Error('malformed shared-view list');
  return list.map(parseView);
}

/** Shared with the organisation, or with `designId` only (that needs Draw on the design). Rename and remove are the same either way. */
export async function createSharedView(organisationId: string, v: { name: string; kind: string; q: string; sorts: readonly SortKey[] }, designId?: string): Promise<ServerView> {
  const path = designId ? designBase(organisationId, designId) : base(organisationId);
  return parseView(parse(await signedFetch('POST', path, body({ name: v.name, kind: v.kind, q: v.q, sorts: v.sorts.map((s) => ({ key: s.key, dir: s.dir })) }))));
}

/** A rename answers the view under a new id. */
export async function renameSharedView(organisationId: string, id: string, name: string): Promise<ServerView> {
  return parseView(parse(await signedFetch('POST', `${base(organisationId)}/${encodeURIComponent(id)}/rename`, body({ name }))));
}

export async function deleteSharedView(organisationId: string, id: string): Promise<void> {
  await signedFetch('DELETE', `${base(organisationId)}/${encodeURIComponent(id)}`);
}
