// Receive and Unsorted (ADR-0094 decision 10; VER-5). Anyone who can read a design takes things in on
// a phone: each becomes an Unsorted entry holding what was read, a note, where it was and up to two
// photos. Someone who can draw turns entries into a device to place, a spare or a part (their own edit,
// made in the design), and then marks them sorted here; or discards them. An entry is its own server
// record, never part of the design. Bodies are canonical JSON; a photo is sent and read as raw bytes.

import { body } from './fieldDefinitions';
import { signedFetch } from './signedFetch';

export type EntryState = 'waiting' | 'sorted' | 'discarded';
const STATES: readonly string[] = ['waiting', 'sorted', 'discarded'];

export interface EntryView {
  id: string;
  addedBy: string;
  addedByName: string;
  createdAt: number;
  /** Where it was: a `room:`, `rack:`, `store:` or `premises:` node id, or null if nobody chose. */
  place: string | null;
  /** The Verify count it came from (its Not in Fathom scan), or null for one received on a phone. */
  countId: string | null;
  /** Who read it, for an entry that came from a count. */
  scannedByName: string | null;
  state: EntryState;
  /** The node it was turned into, once sorted. */
  became: string | null;
  decidedBy: string | null;
  decidedAt: number | null;
  version: number;
  /** Photos held now: 0 to 2, and 0 once sorted or discarded. */
  photos: number;
  /** What was read off its label; empty for a box with none, and once discarded. */
  read: string;
  note: string;
  /** The order it came in against (VER-6): a `stock-item:` id, or null. */
  order: string | null;
}

/** Photos on one entry, and one photo's bytes once the phone has made it smaller. */
export const MAX_PHOTOS = 2;
export const MAX_PHOTO_BYTES = 1_000_000;
/** Entries sorted or discarded in one call. */
export const MAX_PER_DECISION = 100;

const base = (organisationId: string, designId: string): string =>
  `/organisations/${encodeURIComponent(organisationId)}/designs/${encodeURIComponent(designId)}/unsorted`;

function parseEntry(raw: unknown): EntryView {
  const o = (raw ?? {}) as Record<string, unknown>;
  if (
    typeof o.id !== 'string' ||
    typeof o.addedBy !== 'string' ||
    typeof o.createdAt !== 'number' ||
    typeof o.state !== 'string' ||
    !STATES.includes(o.state) ||
    typeof o.version !== 'number' ||
    (o.place !== null && typeof o.place !== 'string') ||
    (o.became !== null && typeof o.became !== 'string')
  ) {
    throw new Error('malformed Unsorted entry in the response');
  }
  const name = (v: unknown): string | null => (typeof v === 'string' && v !== '' ? v : null);
  return {
    id: o.id,
    addedBy: o.addedBy,
    addedByName: name(o.addedByName) ?? 'Someone',
    createdAt: o.createdAt,
    place: o.place,
    countId: name(o.countId),
    scannedByName: name(o.scannedByName),
    state: o.state as EntryState,
    became: o.became,
    decidedBy: name(o.decidedBy),
    decidedAt: typeof o.decidedAt === 'number' ? o.decidedAt : null,
    version: o.version,
    photos: typeof o.photos === 'number' ? o.photos : 0,
    read: typeof o.read === 'string' ? o.read : '',
    note: typeof o.note === 'string' ? o.note : '',
    order: name(o.order),
  };
}

function parse(bytes: Uint8Array): unknown {
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw new Error('malformed Unsorted response: body is not JSON');
  }
}

function parseList(bytes: Uint8Array): EntryView[] {
  const list = parse(bytes);
  if (!Array.isArray(list)) throw new Error('malformed Unsorted list');
  return list.map(parseEntry);
}

/** Someone who can draw gets every waiting entry (and recent decisions); a reader gets their own. */
export async function fetchUnsorted(organisationId: string, designId: string): Promise<EntryView[]> {
  return parseList(await signedFetch('GET', base(organisationId, designId)));
}

/** Takes one thing in. `read` may be empty for a box with no label, kept by its photo or note. */
export async function addEntry(
  organisationId: string,
  designId: string,
  entry: { read: string; note?: string; place?: string; order?: string },
): Promise<EntryView> {
  return parseEntry(parse(await signedFetch('POST', base(organisationId, designId), body(entry))));
}

/** Changes the note on an entry this person added, while it waits. What was read stays as read. */
export async function setEntryNote(organisationId: string, designId: string, entryId: string, note: string): Promise<EntryView> {
  const path = `${base(organisationId, designId)}/${encodeURIComponent(entryId)}/note`;
  return parseEntry(parse(await signedFetch('POST', path, body({ note }))));
}

/** Adds a photo to an entry this person added, while it waits. Two at most. */
export async function addEntryPhoto(organisationId: string, designId: string, entryId: string, bytes: Uint8Array): Promise<EntryView> {
  const path = `${base(organisationId, designId)}/${encodeURIComponent(entryId)}/photos`;
  return parseEntry(parse(await signedFetch('POST', path, bytes)));
}

/** One photo's bytes (slot 1 or 2). */
export async function fetchEntryPhoto(organisationId: string, designId: string, entryId: string, slot: 1 | 2): Promise<Uint8Array> {
  return signedFetch('GET', `${base(organisationId, designId)}/${encodeURIComponent(entryId)}/photos/${slot}`);
}

/** Marks entries sorted, each with the node it became, at the versions read. All or none. */
export async function sortEntries(
  organisationId: string,
  designId: string,
  entries: ReadonlyArray<{ id: string; version: number; became: string }>,
): Promise<EntryView[]> {
  const list = entries.map((e) => ({ id: e.id, ifVersion: e.version, became: e.became }));
  return parseList(await signedFetch('POST', `${base(organisationId, designId)}/sort`, body({ entries: list })));
}

/** Discards entries at the versions read: what was read and the photos are emptied. All or none. */
export async function discardEntries(
  organisationId: string,
  designId: string,
  entries: ReadonlyArray<Pick<EntryView, 'id' | 'version'>>,
): Promise<EntryView[]> {
  const list = entries.map((e) => ({ id: e.id, ifVersion: e.version }));
  return parseList(await signedFetch('POST', `${base(organisationId, designId)}/discard`, body({ entries: list })));
}
