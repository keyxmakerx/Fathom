// The Docs kind's rows (#375): every doc in the design, as the Docs panel lists them, with where the thing it is
// about stands so the Where bar narrows the list. Pure; reads `document/docs.ts`, no schema of its own.
//
// d59 ("Inventory Docs per design") lists docs across designs. A row here carries nothing that ties it to this
// design beyond the doc's own id, so another design's docs can come through the same builder.

import { allDocs, docAbout, thingLabel, type DocView } from '../../document/docs';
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
  return {
    key: d.id,
    selection: null,
    ownerId: null,
    cells: {
      title: d.title,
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
    facets: places ? placeFacets(places) : undefined,
  };
}

/** Every doc, newest change first. */
export function docsRows(doc: Document, placesOf: PlacesOf, nameOf?: NameOf): InvRow[] {
  return allDocs(doc)
    .sort((a, b) => b.when - a.when)
    .map((d) => docRow(doc, d, placesOf, nameOf));
}
