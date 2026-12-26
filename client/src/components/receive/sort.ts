// Sorting at a desk (ADR-0094 decision 10; VER-5), the order of it: the photos are copied from Unsorted
// into the design's own sealed files, the design is changed as ONE undo step and saved, and only then
// are the entries marked sorted on the server. If the edit or its save fails nothing is marked and the
// entries stay waiting; if the marking fails the edit stands and the person is told to undo it or try
// again, as accepting a count does (`verify/decide.ts`).
//
// Units from a purchase (ADR-0111 decision 7) go the same way with two differences: their node ids are
// claimed from the server first, and the save itself marks their offers, so nothing is marked afterwards.

import { refusalSentence } from '../../api/placing';
import type { StoredFile } from '../../api/files';
import type { EntryView } from '../../api/unsorted';
import type { Document } from '../../document/model';
import { imageMime } from '../docs/sniff';
import { isRefused } from '../verify/useCounts';
import type { RefusedReport } from '../design/liveSession';
import type { PartSort } from './boughtKind';
import { claimRanOut, type ClaimHold, type PlaceRow } from './placing';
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
  apply(next: Document, onRefused?: (report: RefusedReport) => void): Promise<{ refused: string } | void>;
}

/** The ticked units from a purchase, and the claims held on them. */
export interface Placing {
  hold: ClaimHold;
  rows: ReadonlyArray<{ row: PlaceRow; kind: SortKind; sort?: PartSort; serial: string; ordered: string | null }>;
}

export type SortResult =
  | {
      ok: true;
      sorted: EntryView[];
      /** The units from a purchase now in the design. */
      placed?: string[];
      /** Those the server would not take, and why. They still wait where they were. */
      leftOut?: { id: string; why: string }[];
    }
  | { ok: false; message: string };

const EXT: Record<string, string> = { 'image/png': 'png', 'image/jpeg': 'jpg', 'image/gif': 'gif', 'image/webp': 'webp' };

/** `entries` with what each becomes and the serial it is to carry (what was read, unless changed), and
 * with them any units from a purchase. */
export async function sortInto(
  deps: SortDeps,
  targets: SortTargets,
  entries: ReadonlyArray<{ entry: EntryView; kind: SortKind; serial: string }>,
  placing?: Placing,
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
      photos.push({ name: `received-${slot}.${ext}`, size: stored.size, fileId: stored.fileId, sha256: stored.sha256 });
    }
    rows.push({ entryId: entry.id, kind, serial, note: entry.note, photos, order: entry.order });
  }

  const bought = placing?.rows ?? [];
  const nothing = bought.length > 0 ? 'nothing was put in' : 'nothing was sorted';
  const Nothing = `${nothing.charAt(0).toUpperCase()}${nothing.slice(1)}.`;
  if (placing) placing.hold.sending = true;
  try {
    for (let attempt = 0; ; attempt += 1) {
      let nodes = new Map<string, string>();
      if (bought.length > 0) {
        const wanted = bought.map((b) => ({ from: b.row.from, id: b.row.id, kind: b.kind === 'device' ? ('chassis' as const) : ('stock-item' as const) }));
        try {
          nodes = await placing!.hold.ensure(wanted, attempt > 0);
        } catch (e) {
          return { ok: false, message: `${Nothing} ${refusalSentence(e)}` };
        }
      }
      const all: SortRow[] = [
        ...rows,
        ...bought.map(
          (b): SortRow => ({
            entryId: b.row.id,
            kind: b.kind,
            serial: b.serial,
            note: '',
            photos: [],
            purchase: { node: nodes.get(b.row.id)!, model: b.row.model, part: b.row.part, condition: b.row.condition, ordered: b.ordered, ...(b.sort ? { sort: b.sort } : {}) },
          }),
        ),
      ];
      const doc = deps.getDoc();
      if (doc === null) return { ok: false, message: 'No design is open.' };
      let planned: ReturnType<typeof planSort>;
      try {
        planned = planSort(doc, targets, all, deps.premisesId, deps.actor ? { actor: deps.actor } : undefined);
      } catch (e) {
        return { ok: false, message: `${e instanceof Error && e.message ? e.message : 'That could not be made.'} ${Nothing}` };
      }
      let refusal: RefusedReport | null = null;
      const saved = await deps.apply(planned.doc, (report) => (refusal = report));
      // Set from inside `apply`, which the compiler cannot see.
      const report = refusal as RefusedReport | null;
      const ours = new Set(nodes.values());
      if (saved && 'refused' in saved) {
        // A claim that ran out on the way is asked for again, once, with new ids.
        if (attempt === 0 && report !== null && report.items.length > 0 && report.items.every((i) => ours.has(i.node) && claimRanOut(i.why))) continue;
        return { ok: false, message: `The edit could not be saved, so ${nothing}. ${saved.refused}` };
      }
      const out = new Set(report?.leftOut ?? []);
      const why = new Map((report?.items ?? []).map((i) => [i.node, i.why]));
      const leftOut = bought.flatMap((b) => {
        const node = nodes.get(b.row.id)!;
        return out.has(node) ? [{ id: b.row.id, why: why.get(node) ?? 'it goes with an item that was left out' }] : [];
      });
      const placed = bought.map((b) => b.row.id).filter((id) => !leftOut.some((l) => l.id === id));
      placing?.hold.placed(placed);
      if (placing && leftOut.length > 0) {
        placing.hold.sending = false;
        await placing.hold.release(leftOut.map((l) => l.id)).catch(() => undefined);
      }
      const also = placing ? { placed, leftOut } : {};
      if (entries.length === 0) return { ok: true, sorted: [], ...also };

      const marked = await deps.store.sort(entries.map(({ entry }) => ({ id: entry.id, version: entry.version, became: planned.became.get(entry.id)! })));
      if (isRefused(marked)) {
        return {
          ok: false,
          message: `The things were added to the design, but Unsorted could not mark them sorted (${marked.refused}). Undo the edit, or sort them again.`,
        };
      }
      return { ok: true, sorted: marked, ...also };
    }
  } finally {
    if (placing) placing.hold.sending = false;
  }
}
