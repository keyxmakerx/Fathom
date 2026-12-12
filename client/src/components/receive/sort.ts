// Sorting at a desk (ADR-0094 decision 10; VER-5), the order of it: the photos are copied from Unsorted
// into the design's own sealed files, the design is changed as ONE undo step and saved, and only then
// are the entries marked sorted on the server. If the edit or its save fails nothing is marked and the
// entries stay waiting; if the marking fails the edit stands and the person is told to undo it or try
// again, as accepting a count does (`verify/decide.ts`).

import type { StoredFile } from '../../api/files';
import type { EntryView } from '../../api/unsorted';
import type { Document } from '../../document/model';
import { imageMime } from '../docs/sniff';
import { isRefused } from '../verify/useCounts';
import { planSort, type SortKind, type SortRow, type SortTargets, type StoredPhoto } from './sortPlan';
import type { UnsortedStore } from './useUnsorted';

export interface SortDeps {
  store: Pick<UnsortedStore, 'photo' | 'sort'>;
  /** The design as it is now (the live one, not a render's copy). */
  getDoc(): Document | null;
  premisesId: string | null;
  actor?: string;
  /** Stores bytes in the design's sealed files (`api/files.storeFile`). */
  storeFile(bytes: Uint8Array): Promise<StoredFile>;
  /** Writes the edit as one undo step and resolves once it is saved (`applyAndConfirm`). */
  apply(next: Document): Promise<{ refused: string } | void>;
}

export type SortResult = { ok: true; sorted: EntryView[] } | { ok: false; message: string };

const EXT: Record<string, string> = { 'image/png': 'png', 'image/jpeg': 'jpg', 'image/gif': 'gif', 'image/webp': 'webp' };

/** `entries` with what each becomes and the serial it is to carry (what was read, unless changed). */
export async function sortInto(
  deps: SortDeps,
  targets: SortTargets,
  entries: ReadonlyArray<{ entry: EntryView; kind: SortKind; serial: string }>,
): Promise<SortResult> {
  const rows: SortRow[] = [];
  for (const { entry, kind, serial } of entries) {
    const photos: StoredPhoto[] = [];
    for (let slot = 1; slot <= entry.photos; slot++) {
      const bytes = await deps.store.photo(entry, slot as 1 | 2);
      if (isRefused(bytes)) return { ok: false, message: `A photo could not be read, so nothing was sorted. ${bytes.refused}` };
      let stored: StoredFile;
      try {
        stored = await deps.storeFile(bytes);
      } catch (e) {
        return { ok: false, message: `A photo could not be stored in the design, so nothing was sorted${e instanceof Error && e.message ? ` (${e.message})` : ''}.` };
      }
      if (stored.media !== 'image') return { ok: false, message: 'The server did not take a photo as a picture, so nothing was sorted.' };
      const ext = EXT[imageMime(bytes) ?? ''] ?? 'jpg';
      photos.push({ name: `received-${slot}.${ext}`, size: bytes.length, fileId: stored.fileId, sha256: stored.sha256 });
    }
    rows.push({ entryId: entry.id, kind, serial, note: entry.note, photos, order: entry.order });
  }

  const doc = deps.getDoc();
  if (doc === null) return { ok: false, message: 'No design is open.' };
  let planned: ReturnType<typeof planSort>;
  try {
    planned = planSort(doc, targets, rows, deps.premisesId, deps.actor ? { actor: deps.actor } : undefined);
  } catch (e) {
    return { ok: false, message: `${e instanceof Error && e.message ? e.message : 'That could not be made'} Nothing was sorted.` };
  }
  const saved = await deps.apply(planned.doc);
  if (saved && 'refused' in saved) return { ok: false, message: `The edit could not be saved, so nothing was sorted. ${saved.refused}` };

  const marked = await deps.store.sort(entries.map(({ entry }) => ({ id: entry.id, version: entry.version, became: planned.became.get(entry.id)! })));
  if (isRefused(marked)) {
    return {
      ok: false,
      message: `The things were added to the design, but Unsorted could not mark them sorted (${marked.refused}). Undo the edit, or sort them again.`,
    };
  }
  return { ok: true, sorted: marked };
}
