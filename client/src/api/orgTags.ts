// The organisation's tag list (migration 0160, sign-off d86). Every member reads it, so Add tag
// can offer it; only the organisation's Steward changes it, and a rename, delete or merge reaches
// every design as one change each, in the Steward's name.

import { body } from './fieldDefinitions';
import { arrayOf, asRec, int, jsonBody, optStr, str } from './json';
import { signedFetch } from './signedFetch';

export interface OrgTag {
  id: string;
  name: string;
  meaning: string | null;
  /** Its names before its renames, newest first: a design still holding one is offered to merge. */
  was: string[];
}

/** A tag in the list, with where Steward › Tags counted it. */
export interface OrgTagUse extends OrgTag {
  designs: number;
  things: number;
}

/** A tag found only in designs, with each design that holds it. */
export interface LooseTag {
  name: string;
  designs: { design: string; designName: string | null; things: number }[];
}

export interface TagEstate {
  tags: OrgTagUse[];
  loose: LooseTag[];
  designs: number;
  /** Designs whose index is still catching up, so the counts may be short. */
  behind: number;
}

/** What reaching every design did: how many changed, and the ones that refused. */
export interface Reached {
  changed: number;
  refused: { design: string; designName: string | null; why: string }[];
}

const base = (organisationId: string): string => `/organisations/${encodeURIComponent(organisationId)}/tags`;

const WHAT = 'organisation tag';
const parse = (bytes: Uint8Array): unknown => jsonBody(bytes, WHAT);

function parseTag(raw: unknown): OrgTag {
  const o = asRec(raw, WHAT);
  const was = Array.isArray(o.was) ? o.was : [];
  return {
    id: str(o, 'id', WHAT),
    name: str(o, 'name', WHAT),
    meaning: optStr(o, 'meaning', WHAT),
    was: was.map((w) => {
      if (typeof w !== 'string') throw new Error(`malformed ${WHAT} response: bad was`);
      return w;
    }),
  };
}

function parseReached(raw: unknown): Reached | null {
  if (raw === null || raw === undefined) return null;
  const o = asRec(raw, WHAT);
  return {
    changed: int(o, 'changed', WHAT),
    refused: arrayOf(o, 'refused', WHAT).map((r) => {
      const x = asRec(r, WHAT);
      return { design: str(x, 'design', WHAT), designName: optStr(x, 'designName', WHAT), why: str(x, 'why', WHAT) };
    }),
  };
}

export function parseEstate(raw: unknown): TagEstate {
  const o = asRec(raw, WHAT);
  return {
    tags: arrayOf(o, 'tags', WHAT).map((t) => ({ ...parseTag(t), designs: int(asRec(t, WHAT), 'designs', WHAT), things: int(asRec(t, WHAT), 'things', WHAT) })),
    loose: arrayOf(o, 'loose', WHAT).map((l) => {
      const x = asRec(l, WHAT);
      return {
        name: str(x, 'name', WHAT),
        designs: arrayOf(x, 'designs', WHAT).map((d) => {
          const y = asRec(d, WHAT);
          return { design: str(y, 'design', WHAT), designName: optStr(y, 'designName', WHAT), things: int(y, 'things', WHAT) };
        }),
      };
    }),
    designs: int(o, 'designs', WHAT),
    behind: int(o, 'behind', WHAT),
  };
}

export async function fetchOrgTags(organisationId: string): Promise<OrgTag[]> {
  const list = parse(await signedFetch('GET', base(organisationId)));
  if (!Array.isArray(list)) throw new Error('malformed organisation tag list');
  return list.map(parseTag);
}

export async function fetchTagEstate(organisationId: string): Promise<TagEstate> {
  return parseEstate(parse(await signedFetch('POST', `${base(organisationId)}/estate`, body({}))));
}

export async function createOrgTag(organisationId: string, name: string, meaning: string | null): Promise<OrgTag> {
  const sent: Record<string, unknown> = { name };
  if (meaning !== null && meaning.trim() !== '') sent.meaning = meaning;
  return parseTag(parse(await signedFetch('POST', base(organisationId), body(sent))));
}

/** Rename a tag (reaching every design) or give it a new meaning (`null` clears it). */
export async function editOrgTag(
  organisationId: string,
  id: string,
  change: { name?: string; meaning?: string | null },
): Promise<{ tag: OrgTag; reached: Reached | null }> {
  const o = asRec(parse(await signedFetch('POST', `${base(organisationId)}/${encodeURIComponent(id)}`, body(change))), WHAT);
  return { tag: parseTag(o.tag), reached: parseReached(o.reached) };
}

export async function deleteOrgTag(organisationId: string, id: string): Promise<Reached | null> {
  const o = asRec(parse(await signedFetch('DELETE', `${base(organisationId)}/${encodeURIComponent(id)}`)), WHAT);
  return parseReached(o.reached);
}

/** A tag found only in designs is taken off every design: it finishes a delete that did not reach them all. */
export async function clearLooseTag(organisationId: string, name: string): Promise<Reached | null> {
  const o = asRec(parse(await signedFetch('POST', `${base(organisationId)}/clear`, body({ name }))), WHAT);
  return parseReached(o.reached);
}

/** A tag found only in designs becomes the list's tag `into` in every design. */
export async function mergeIntoOrgTag(organisationId: string, from: string, into: string): Promise<Reached | null> {
  const o = asRec(parse(await signedFetch('POST', `${base(organisationId)}/merge`, body({ from, into }))), WHAT);
  return parseReached(o.reached);
}

const cache = new Map<string, Promise<OrgTag[]>>();

/** The list, fetched once per organisation for Add tag; a failure offers nothing and is asked
 * again next time. Steward › Tags calls `forgetOrgTags` after a change. */
export function organisationTags(organisationId: string): Promise<OrgTag[]> {
  let p = cache.get(organisationId);
  if (p === undefined) {
    p = fetchOrgTags(organisationId).catch(() => {
      cache.delete(organisationId);
      return [];
    });
    cache.set(organisationId, p);
  }
  return p;
}

export function forgetOrgTags(organisationId: string): void {
  cache.delete(organisationId);
}
