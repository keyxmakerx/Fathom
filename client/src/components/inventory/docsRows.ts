// The Docs kind's rows (#375): every doc in the design, as the Docs panel lists them, with where the thing it is
// about stands so the Where bar narrows the list. Pure; reads `document/docs.ts`, no schema of its own.
//
// d59 (#59): the design's doc library. Each row says its kind (`kind:runbook` filters by it, `kind:device_page` or
// `kind:"device page"` for a device's page) and what its text links to, by the names those things have now.

import { allDocs, docAbout, docKindWord, thingLabel, type DocView } from '../../document/docs';
import { linkedWords } from '../../document/docRefs';
import { parseNodeId, type Document } from '../../document/model';
import { isoDayNumber, isoDayOf } from './query';
import { formatLastChange } from './rows';
import type { InvRow } from './kinds';
import { placeFacets } from './kinds';
import { uniquePlaces, type PlacesOf } from './thingPlaces';

/** The word the `on:` filter takes for what a doc is about. */
const ON_WORD: Readonly<Record<string, string>> = {
  Device: 'device',
  Chassis: 'device',
  PhysicalPort: 'port',
  Cable: 'cable',
  Rack: 'rack',
  PassiveNode: 'patch panel',
};

export function docOnWord(d: Pick<DocView, 'model' | 'ownerId'>): string {
  if (d.model) return 'model';
  if (!d.ownerId) return 'design';
  return ON_WORD[parseNodeId(d.ownerId).kind] ?? 'other';
}

/** A thing's name for the About column where the design gives it none: an unlabelled cable reads as its two
 * ends, as the cable list names it. */
export type NameOf = (id: string) => string | undefined;

export function docRow(doc: Document, d: DocView, placesOf: PlacesOf, nameOf?: NameOf): InvRow {
  const files = d.files.length;
  const changedDay = d.when > 0 ? isoDayNumber(isoDayOf(d.when)) : null;
  // A doc about one thing stands where that thing stands; a model or design doc belongs to every place.
  const places = d.ownerId && !d.model ? uniquePlaces(placesOf(d.ownerId)) : undefined;
  const kindWord = docKindWord(d.kind);
  const linksTo = linkedWords(doc, d.body);
  return {
    key: d.id,
    selection: null,
    ownerId: null,
    cells: {
      title: d.title,
      kind: kindWord,
      linksto: linksTo.length > 3 ? `${linksTo.slice(0, 3).join(' · ')} · ${linksTo.length - 3} more` : linksTo.join(' · '),
      about: docAbout(d, (id) => (parseNodeId(id).kind === 'Cable' ? nameOf?.(id) : undefined) || thingLabel(doc, id)),
      on: docOnWord(d),
      files: files === 0 ? '' : String(files),
      links: d.links.length === 0 ? '' : String(d.links.length),
      changed: d.when > 0 ? formatLastChange(d.when) : '',
    },
    tags: [],
    ids: {},
    title: d.title,
    sort: { changed: d.when, files, links: d.links.length },
    nums: { files, links: d.links.length, ...(changedDay !== null ? { changed: changedDay } : {}) },
    places,
    facets: { ...(places ? placeFacets(places) : {}), kind: [kindWord.toLowerCase(), d.kind] },
  };
}

/** Every doc, newest change first. */
export function docsRows(doc: Document, placesOf: PlacesOf, nameOf?: NameOf): InvRow[] {
  return allDocs(doc)
    .sort((a, b) => b.when - a.when)
    .map((d) => docRow(doc, d, placesOf, nameOf));
}
