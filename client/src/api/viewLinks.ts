// View links (#50, Sign-offs pick A): `crates/fathom-server/src/design_api/view_link_routes.rs`.
// A Steward of the whole organisation allows them; a Steward of a design's folder makes one, a
// snapshot at the levels ticked (layout always, addresses and notes when ticked), for 1 to 30
// days; someone with no account opens it at `/view#vl_…`. The token travels in the fragment
// and in the open's body, never a path or a query.

import { ApiRefusal, refusalFrom } from './errors';
import { body } from './fieldDefinitions';
import { arrayOf, asRec, bool, int, jsonObject, optInt, optStr, str, type Rec } from './json';
import { parseCatalogueModel, type CatalogueModel } from './catalogue';
import { signedFetch } from './signedFetch';

export interface ViewLinkSettings {
  allowed: boolean;
  defaultDays: number;
  maxDays: number;
}

export interface ViewLink {
  id: string;
  design: string;
  designName: string | null;
  designVersion: number;
  madeBy: string;
  madeByName: string;
  madeAt: number;
  expiresAt: number;
  endedAt: number | null;
  endedByName: string | null;
  addresses: boolean;
  notes: boolean;
  opens: number;
  lastOpenedAt: number | null;
  /** Opens now: not ended, not expired, and links still allowed. */
  live: boolean;
}

export interface ViewLinkList extends ViewLinkSettings {
  links: ViewLink[];
}

export interface MadeViewLink {
  link: ViewLink;
  /** `/view#vl_…`: the whole link is this server's origin and this. Shown once. */
  path: string;
}

/** What someone with the link sees. */
export interface OpenedViewLink {
  name: string | null;
  madeAt: number;
  expiresAt: number;
  addresses: boolean;
  notes: boolean;
  withheld: number;
  models: CatalogueModel[];
  /** The snapshot in the design's plaintext face, for `document/plain`'s `readPlain`. */
  design: string;
}

const W = 'view link';

const org = (organisationId: string) => `/organisations/${encodeURIComponent(organisationId)}`;

function parseSettings(r: Rec): ViewLinkSettings {
  return { allowed: bool(r, 'allowed', W), defaultDays: int(r, 'defaultDays', W), maxDays: int(r, 'maxDays', W) };
}

export function parseViewLink(value: unknown): ViewLink {
  const r = asRec(value, W);
  return {
    id: str(r, 'id', W),
    design: str(r, 'design', W),
    designName: optStr(r, 'designName', W),
    designVersion: int(r, 'designVersion', W),
    madeBy: str(r, 'madeBy', W),
    madeByName: str(r, 'madeByName', W),
    madeAt: int(r, 'madeAt', W),
    expiresAt: int(r, 'expiresAt', W),
    endedAt: optInt(r, 'endedAt', W),
    endedByName: optStr(r, 'endedByName', W),
    addresses: bool(r, 'addresses', W),
    notes: bool(r, 'notes', W),
    opens: int(r, 'opens', W),
    lastOpenedAt: optInt(r, 'lastOpenedAt', W),
    live: bool(r, 'live', W),
  };
}

function parseList(bytes: Uint8Array): ViewLinkList {
  const r = jsonObject(bytes, W);
  return { ...parseSettings(r), links: arrayOf(r, 'links', W).map(parseViewLink) };
}

export async function fetchViewLinkSettings(organisationId: string): Promise<ViewLinkSettings> {
  return parseSettings(jsonObject(await signedFetch('GET', `${org(organisationId)}/view-links/settings`), W));
}

export async function setViewLinksAllowed(organisationId: string, allowed: boolean): Promise<ViewLinkSettings> {
  return parseSettings(jsonObject(await signedFetch('POST', `${org(organisationId)}/view-links/settings`, body({ allowed })), W));
}

export async function fetchOrganisationViewLinks(organisationId: string): Promise<ViewLinkList> {
  return parseList(await signedFetch('GET', `${org(organisationId)}/view-links`));
}

export async function fetchDesignViewLinks(organisationId: string, designId: string): Promise<ViewLinkList> {
  return parseList(await signedFetch('GET', `${org(organisationId)}/designs/${encodeURIComponent(designId)}/view-links`));
}

export async function makeViewLink(
  organisationId: string,
  designId: string,
  ask: { days: number; addresses: boolean; notes: boolean },
): Promise<MadeViewLink> {
  const r = jsonObject(
    await signedFetch('POST', `${org(organisationId)}/designs/${encodeURIComponent(designId)}/view-links`, body(ask)),
    W,
  );
  const path = str(r, 'path', W);
  if (!/^\/view#vl_[0-9a-f]{64}$/.test(path)) throw new Error('malformed view link response: path');
  return { link: parseViewLink(r.link), path };
}

export async function endViewLink(organisationId: string, linkId: string): Promise<void> {
  await signedFetch('POST', `${org(organisationId)}/view-links/${encodeURIComponent(linkId)}/end`);
}

/** The token in a `/view#vl_…` address, or `null`. */
export function viewTokenFromLocation(location: { pathname?: string; hash?: string }): string | null {
  const path = (location.pathname ?? '').replace(/\/+$/, '');
  if (path !== '/view') return null;
  const token = (location.hash ?? '').replace(/^#/, '').trim();
  return /^vl_[0-9a-f]{64}$/.test(token) ? token : null;
}

/** Open a view link: unsigned, the token in the body. A refusal is an `ApiRefusal` carrying the
 * server's own sentence (ended, expired, links turned off, or no such link). */
export async function openViewLink(token: string, fetcher: typeof fetch = fetch): Promise<OpenedViewLink> {
  const response = await fetcher('/view-links/open', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    // Canonical JSON ends in exactly one LF (`fathom_canon`); `JSON.stringify` of this one-key object is otherwise canonical.
    body: `${JSON.stringify({ token })}\n`,
    credentials: 'omit',
    referrerPolicy: 'no-referrer',
    cache: 'no-store',
  });
  if (!response.ok) throw await refusalFrom(response);
  const r = jsonObject(new Uint8Array(await response.arrayBuffer()), W);
  const enc = new TextEncoder();
  return {
    name: optStr(r, 'name', W),
    madeAt: int(r, 'madeAt', W),
    expiresAt: int(r, 'expiresAt', W),
    addresses: bool(r, 'addresses', W),
    notes: bool(r, 'notes', W),
    withheld: int(r, 'withheld', W),
    models: arrayOf(r, 'models', W).map((m) => parseCatalogueModel(enc.encode(JSON.stringify(m)))),
    design: str(r, 'design', W),
  };
}

/** What a link shows, in words: "Layout", "Layout and addresses", "Layout, addresses and notes". */
export function viewLinkShows(link: { addresses: boolean; notes: boolean }): string {
  if (link.addresses && link.notes) return 'Layout, addresses and notes';
  if (link.addresses) return 'Layout and addresses';
  if (link.notes) return 'Layout and notes';
  return 'Layout only';
}

export { ApiRefusal };
