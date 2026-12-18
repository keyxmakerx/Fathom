// The design's Unsorted entries (ADR-0094 decision 10; VER-5): fetched when a design opens and again
// whenever the window regains focus, so boxes received on a phone show up at the desk without a
// reload. A reader holds their own; someone with Draw holds every waiting one. Nothing here touches
// the design itself: turning an entry into something is `sort.ts`, through the ordinary edit path.

import { useCallback, useEffect, useMemo, useState } from 'react';

import {
  addEntry,
  addEntryPhoto,
  discardEntries,
  fetchEntryPhoto,
  fetchUnsorted,
  setEntryNote,
  sortEntries,
  type EntryView,
} from '../../api/unsorted';
import { refusalWords, type Refused } from '../verify/useCounts';
import { shrinkPhoto } from './shrink';

export interface UnsortedStore {
  list: readonly EntryView[];
  loaded: boolean;
  refresh(): Promise<void>;
  add(entry: { read: string; note?: string; place?: string; order?: string }): Promise<Refused | EntryView>;
  setNote(entry: Pick<EntryView, 'id'>, note: string): Promise<Refused | EntryView>;
  /** Makes the photo smaller (and drops what the camera wrote beside the pixels), then sends it. */
  addPhoto(entry: Pick<EntryView, 'id'>, file: Blob): Promise<Refused | EntryView>;
  photo(entry: Pick<EntryView, 'id'>, slot: 1 | 2): Promise<Refused | Uint8Array>;
  sort(entries: ReadonlyArray<{ id: string; version: number; became: string }>): Promise<Refused | EntryView[]>;
  discard(entries: ReadonlyArray<Pick<EntryView, 'id' | 'version'>>): Promise<Refused | EntryView[]>;
}

/** `refusalWords`, with a conflict said about entries rather than a count. */
function words(e: unknown, fallback: string): Refused {
  const r = refusalWords(e, fallback);
  return r.conflict ? { refused: 'Someone else sorted or discarded one of these first.', conflict: true } : r;
}

export function useUnsorted(organisationId: string, designId: string | undefined): UnsortedStore {
  const [list, setList] = useState<readonly EntryView[]>([]);
  const [loaded, setLoaded] = useState(false);

  const refresh = useCallback(async () => {
    if (!designId) return;
    try {
      setList(await fetchUnsorted(organisationId, designId));
      setLoaded(true);
    } catch {
      // Keep the last list; it is looked at again on the next focus.
    }
  }, [organisationId, designId]);

  useEffect(() => {
    void refresh();
    const onFocus = () => void refresh();
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [refresh]);

  const put = useCallback((made: readonly EntryView[]) => {
    const ids = new Set(made.map((m) => m.id));
    setList((l) => [...l.filter((x) => !ids.has(x.id)), ...made].sort((a, b) => a.createdAt - b.createdAt || a.id.localeCompare(b.id)));
  }, []);

  return useMemo<UnsortedStore>(
    () => ({
      list,
      loaded,
      refresh,
      async add(entry) {
        if (!designId) return { refused: 'No design is open.' };
        try {
          const made = await addEntry(organisationId, designId, entry);
          put([made]);
          return made;
        } catch (e) {
          return words(e, 'That was refused.');
        }
      },
      async setNote(entry, note) {
        if (!designId) return { refused: 'No design is open.' };
        try {
          const made = await setEntryNote(organisationId, designId, entry.id, note);
          put([made]);
          return made;
        } catch (e) {
          return words(e, 'That note was refused.');
        }
      },
      async addPhoto(entry, file) {
        if (!designId) return { refused: 'No design is open.' };
        const small = await shrinkPhoto(file);
        if ('refused' in small) return small;
        try {
          const made = await addEntryPhoto(organisationId, designId, entry.id, small.bytes);
          put([made]);
          return made;
        } catch (e) {
          return words(e, 'That photo was refused.');
        }
      },
      async photo(entry, slot) {
        if (!designId) return { refused: 'No design is open.' };
        try {
          return await fetchEntryPhoto(organisationId, designId, entry.id, slot);
        } catch (e) {
          return words(e, 'That photo could not be read.');
        }
      },
      async sort(entries) {
        if (!designId) return { refused: 'No design is open.' };
        try {
          const done = await sortEntries(organisationId, designId, entries);
          put(done);
          return done;
        } catch (e) {
          void refresh();
          return words(e, 'That was refused.');
        }
      },
      async discard(entries) {
        if (!designId) return { refused: 'No design is open.' };
        try {
          const done = await discardEntries(organisationId, designId, entries);
          put(done);
          return done;
        } catch (e) {
          void refresh();
          return words(e, 'That was refused.');
        }
      },
    }),
    [list, loaded, refresh, organisationId, designId, put],
  );
}
