// `GET /organisations/{organisation}/scopes`. This route is being added by
// another builder in parallel with this slice, so it cannot be exercised
// against a live server here — its contract is fixed ahead of that landing
// (per the brief that commissioned this file): a JSON array, ordered by
// `path`, of every scope the caller may at least read. Each element:
// `{"scope_id": string, "parent_scope_id": string | null, "kind": string,
// "display_name": string, "depth": number, "path": string, "capability":
// string}`.
//
// **An ancestor the caller may not read is absent even when its descendant
// is present.** A tree built from `parent_scope_id` may therefore have
// several roots, and a scope's displayed path is drawn only from the
// highest ancestor that actually came back — never an invented one. See
// `docs/OPEN-QUESTIONS.md` D11 and
// `docs/decisions/adr-0047-the-shell-four-kinds-of-thing.md` §2.
//
// `createScope` below is `POST /organisations/{organisation}/scopes`, added
// alongside this route by the same parallel build — ADR-0054 §3: "a steward
// of the parent creates a scope," by a route taking `{parent, label}` in the
// body and answering one scope, the same object shape this file's own list
// reads. `parseScope` is split out of `parseScopes` so both read it.

import { concatBytes, lp, utf8 } from '../crypto/bytes';
import { body } from './fieldDefinitions';
import { signedFetch } from './signedFetch';

export interface Scope {
  scopeId: string;
  parentScopeId: string | null;
  kind: string;
  displayName: string;
  depth: number;
  path: string;
  capability: string;
  /** ADR-0074 §1: what kind of place this folder is (`place.ts` names the words). Absent
   * or `null` until a steward says. */
  placeForm?: string | null;
  /** ADR-0074 §2: hub, branch, customer or other, set by hand; never on a closet. */
  placeRole?: string | null;
  /** ADR-0095 decision 7: where a steward put this site on the overview, in its own pixels; absent or `null` until
   * someone does. */
  mapAt?: readonly [number, number] | null;
  /** ADR-0095 decision 10: the hub a customer site folds behind, set by hand; absent or `null` for none. */
  servedBy?: string | null;
}

/** ADR-0074: a folder's place kind and role, `null` for none. */
export interface Place {
  form: string | null;
  role: string | null;
}

const REQUIRED_STRING_FIELDS = ['scope_id', 'kind', 'display_name', 'path', 'capability'] as const;

/**
 * Decode and validate one scope object — the shape one element of
 * `/organisations/{organisation}/scopes`'s array holds, and (ADR-0054 §3)
 * the whole body `createScope`'s route answers with. `label` names which
 * body this came from in a thrown message without this function needing to
 * know which caller it is.
 */
export function parseScope(entry: unknown, label: string): Scope {
  if (typeof entry !== 'object' || entry === null) {
    throw new Error(`malformed scopes response: ${label} is not an object`);
  }
  const record = entry as Record<string, unknown>;
  for (const field of REQUIRED_STRING_FIELDS) {
    if (typeof record[field] !== 'string' || (record[field] as string).length === 0) {
      throw new Error(`malformed scopes response: ${label} has no ${field}`);
    }
  }
  if (record.parent_scope_id !== null && typeof record.parent_scope_id !== 'string') {
    throw new Error(`malformed scopes response: ${label} has no parent_scope_id`);
  }
  if (typeof record.depth !== 'number') {
    throw new Error(`malformed scopes response: ${label} has no depth`);
  }
  // A server from before ADR-0074 sends neither place word; that reads as none.
  for (const field of ['place_form', 'place_role'] as const) {
    if (record[field] !== undefined && record[field] !== null && typeof record[field] !== 'string') {
      throw new Error(`malformed scopes response: ${label} has a bad ${field}`);
    }
  }
  return {
    scopeId: record.scope_id as string,
    parentScopeId: record.parent_scope_id as string | null,
    kind: record.kind as string,
    displayName: record.display_name as string,
    depth: record.depth,
    path: record.path as string,
    capability: record.capability as string,
    ...(typeof record.place_form === 'string' ? { placeForm: record.place_form } : {}),
    ...(typeof record.place_role === 'string' ? { placeRole: record.place_role } : {}),
    // A server from before ADR-0095 sends neither; that reads as none.
    ...(isSpot(record.map_at) ? { mapAt: [record.map_at[0], record.map_at[1]] as const } : {}),
    ...(typeof record.served_by === 'string' ? { servedBy: record.served_by } : {}),
  };
}

function isSpot(v: unknown): v is [number, number] {
  return Array.isArray(v) && v.length === 2 && v.every((n) => typeof n === 'number' && Number.isInteger(n));
}

/**
 * Decode and validate one `/organisations/{organisation}/scopes` response
 * body. Throws a plain `Error` — not `ApiRefusal`, which `errors.ts`
 * reserves for a refusal the server itself sent — when the body is not the
 * shape the fixed contract promises: not JSON, not an array, or an element
 * missing a required field or holding the wrong type for it. Mirrors
 * `designs.ts`'s `parseDesigns` and `organisations.ts`'s
 * `parseOrganisations`.
 */
export function parseScopes(bytes: Uint8Array): Scope[] {
  const text = new TextDecoder().decode(bytes);
  let parsed: unknown;
  try {
    parsed = text.length > 0 ? JSON.parse(text) : [];
  } catch {
    throw new Error('malformed scopes response: body is not JSON');
  }
  if (!Array.isArray(parsed)) {
    throw new Error('malformed scopes response: body is not a JSON array');
  }
  return parsed.map((entry, index) => parseScope(entry, `entry ${index}`));
}

/**
 * `POST /organisations/{organisation}/scopes` — ADR-0054 §3: "a steward of
 * the parent creates a scope," by a route that takes the parent and a
 * label. Answers with one scope, the same object shape `parseScopes` reads
 * out of the list.
 *
 * `parent: null` names the one case ADR-0054 §3 does not spell out in
 * terms this file can check on its own: an organisation with no scope yet
 * has nothing an account could already be "a steward of a scope" in, so
 * `Home` offers this only as "of the organisation" instead (Home's own
 * brief) — this function sends `null` through unchanged and lets the server
 * decide, and hold, who that is; it does not gate on it, and neither does
 * the caller: a refusal here is a refusal to render, through the same
 * `describeError` path every other action on this screen already uses.
 *
 * `create_scope_handler`'s own wire shape, not JSON: two length-prefixed
 * fields, `crypto::read_lp` twice over (`design_api.rs`'s doc on the
 * handler) — the parent scope id, empty for a new root network, then the
 * label. `bytes.ts`'s `lp`/`concatBytes`/`utf8` are the same helpers
 * `auth.ts` and `enrolment.ts` already use for this server's other
 * length-prefixed routes.
 */
export async function createScope(
  organisationId: string,
  parent: string | null,
  label: string,
  place?: Place,
): Promise<Scope> {
  const path = `/organisations/${encodeURIComponent(organisationId)}/scopes`;
  // ADR-0074: the place kind and role follow the label when given, each empty for none.
  const body = place
    ? concatBytes(lp(utf8(parent ?? '')), lp(utf8(label)), placeBody(place))
    : concatBytes(lp(utf8(parent ?? '')), lp(utf8(label)));
  const response = await signedFetch('POST', path, body);
  return parseOne(response, 'the create response');
}

/**
 * `POST /organisations/{organisation}/scopes/{scope}/place`: ADR-0074 §1 and §2, a
 * steward of the folder sets what kind of place it is and its role. Two length-prefixed
 * fields, each empty to clear. Answers the folder in the list's shape.
 */
export async function setScopePlace(organisationId: string, scopeId: string, place: Place): Promise<Scope> {
  const path = `/organisations/${encodeURIComponent(organisationId)}/scopes/${encodeURIComponent(scopeId)}/place`;
  const response = await signedFetch('POST', path, placeBody(place));
  return parseOne(response, 'the place response');
}

/** What `setScopeOverview` changes: a key left out stays as it is; `null` clears it. */
export interface OverviewFacts {
  at?: readonly [number, number] | null;
  servedBy?: string | null;
}

/**
 * `POST /organisations/{organisation}/scopes/{scope}/overview` (ADR-0095 decisions 7 and 10): a steward of the folder
 * keeps where it sits on the overview, and for a customer site the hub that serves it. Answers the folder in the
 * list's shape.
 */
export async function setScopeOverview(organisationId: string, scopeId: string, facts: OverviewFacts): Promise<Scope> {
  const path = `/organisations/${encodeURIComponent(organisationId)}/scopes/${encodeURIComponent(scopeId)}/overview`;
  const req: Record<string, unknown> = {};
  if (facts.at !== undefined) req.at = facts.at == null ? null : [Math.round(facts.at[0]), Math.round(facts.at[1])];
  if (facts.servedBy !== undefined) req.servedBy = facts.servedBy;
  const response = await signedFetch('POST', path, body(req));
  return parseOne(response, 'the overview response');
}

function placeBody(place: Place): Uint8Array {
  return concatBytes(lp(utf8(place.form ?? '')), lp(utf8(place.role ?? '')));
}

function parseOne(bytes: Uint8Array, label: string): Scope {
  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw new Error(`malformed scopes response: ${label} is not JSON`);
  }
  return parseScope(parsed, label);
}

/** Every scope the signed-in account may at least read within
 * `organisationId`, ordered by `path` (the server's own ordering; the
 * caller should not need to re-sort for display, but the helpers below
 * sort explicitly rather than trust it). */
export async function fetchScopes(organisationId: string): Promise<Scope[]> {
  const path = `/organisations/${encodeURIComponent(organisationId)}/scopes`;
  const bytes = await signedFetch('GET', path);
  return parseScopes(bytes);
}

export interface ScopeTreeNode {
  scope: Scope;
  children: ScopeTreeNode[];
}

/**
 * Arrange `scopes` into a forest: children nest under their
 * `parentScopeId`, sorted by `path` at every level. A scope is a root of
 * the forest either because it truly has no parent (`parentScopeId` is
 * `null`) or because its parent was never sent — an ancestor the caller
 * may not read, per this route's own contract — so **several roots is the
 * normal case**, not an error. Pure and total: never throws, never invents
 * a scope that was not in `scopes`.
 */
export function buildScopeForest(scopes: readonly Scope[]): ScopeTreeNode[] {
  const byId = new Map(scopes.map((scope) => [scope.scopeId, scope]));
  const childrenOf = new Map<string, Scope[]>();
  const roots: Scope[] = [];

  for (const scope of scopes) {
    if (scope.parentScopeId !== null && byId.has(scope.parentScopeId)) {
      const siblings = childrenOf.get(scope.parentScopeId) ?? [];
      siblings.push(scope);
      childrenOf.set(scope.parentScopeId, siblings);
    } else {
      roots.push(scope);
    }
  }

  function toNode(scope: Scope): ScopeTreeNode {
    const children = (childrenOf.get(scope.scopeId) ?? [])
      .slice()
      .sort((a, b) => a.path.localeCompare(b.path))
      .map(toNode);
    return { scope, children };
  }

  return roots
    .slice()
    .sort((a, b) => a.path.localeCompare(b.path))
    .map(toNode);
}

/**
 * The chain of scopes leading to `scopeId`, root-most first, ending in
 * `scopeId` itself — drawn from `parentScopeId` links within `scopes`, per
 * this route's own rule: it climbs only as far as an ancestor was actually
 * sent, and stops rather than inventing one that was not. `[]` when
 * `scopeId` itself is not present in `scopes` — there is nothing to draw a
 * path to.
 */
export function pathTo(scopes: readonly Scope[], scopeId: string): Scope[] {
  const byId = new Map(scopes.map((scope) => [scope.scopeId, scope]));
  const target = byId.get(scopeId);
  if (!target) {
    return [];
  }
  const chain: Scope[] = [target];
  let current = target;
  while (current.parentScopeId !== null) {
    const parent = byId.get(current.parentScopeId);
    if (!parent) {
      break;
    }
    chain.unshift(parent);
    current = parent;
  }
  return chain;
}
