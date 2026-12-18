// Shared views (INV-1): the organisation's, and this design's (d48), loaded once per organisation and design, and
// shared, renamed or removed through the server, which decides who may. A refusal comes back in words.

import { useCallback, useEffect, useState } from 'react';

import { ApiRefusal } from '../../api/errors';
import { createSharedView, deleteSharedView, fetchDesignSharedViews, fetchSharedViews, renameSharedView } from '../../api/sharedViews';
import type { SortKey } from './listState';
import { fromServer, replaceShared, type SavedView } from './views';

export interface SharedViews {
  views: readonly SavedView[];
  /** What went wrong with the last load or change, in words; null when nothing did. */
  error: string | null;
  /** `toDesign`: shared with this design only (needs Draw on it); otherwise with the organisation. */
  share: (v: { kind: string; name: string; q: string; sorts: readonly SortKey[] }, toDesign?: boolean) => Promise<SavedView | null>;
  rename: (v: SavedView, name: string) => Promise<SavedView | null>;
  remove: (v: SavedView) => Promise<boolean>;
}

export function refusalWords(e: unknown, what: 'share' | 'share-design' | 'change'): string {
  if (e instanceof ApiRefusal && e.status === 403) {
    if (what === 'share-design') return 'Sharing with this design needs Draw on it.';
    return what === 'share' ? 'Sharing a view needs Draw somewhere in this organisation.' : 'Only the person who shared it, or a Steward, can change it.';
  }
  if (e instanceof ApiRefusal && e.status === 404) return 'That view has gone. Someone may have removed it.';
  return what === 'change' ? 'That view could not be changed. Try again.' : 'That view could not be shared. Try again.';
}

export function useSharedViews(organisationId: string, designId?: string | null): SharedViews {
  const [views, setViews] = useState<SavedView[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!organisationId) return undefined;
    let live = true;
    // A design's list that cannot be read leaves the organisation's standing, and says so.
    let designFailed = false;
    const ofDesign = designId
      ? fetchDesignSharedViews(organisationId, designId).catch(() => {
          designFailed = true;
          return [];
        })
      : Promise.resolve([]);
    Promise.all([fetchSharedViews(organisationId), ofDesign])
      .then(([list, mine]) => {
        if (!live) return;
        setViews(fromServer([...list, ...mine]));
        setError(designFailed ? 'Views shared with this design could not be loaded. Reopen Inventory to try again.' : null);
      })
      .catch(() => {
        if (live) setError('Shared views could not be loaded. Reopen Inventory to try again.');
      });
    return () => {
      live = false;
    };
  }, [organisationId, designId]);

  const share = useCallback(
    async (v: { kind: string; name: string; q: string; sorts: readonly SortKey[] }, toDesign = false) => {
      // Sharing with a design that is not open must not fall through to the whole organisation.
      if (toDesign && !designId) {
        setError('Open a design to share a view with it.');
        return null;
      }
      try {
        const made = fromServer([await createSharedView(organisationId, { ...v, name: v.name.trim() || 'Shared view' }, toDesign ? (designId ?? undefined) : undefined)])[0]!;
        setViews((all) => [...all, made]);
        setError(null);
        return made;
      } catch (e) {
        setError(refusalWords(e, toDesign ? 'share-design' : 'share'));
        return null;
      }
    },
    [organisationId, designId],
  );

  const rename = useCallback(
    async (v: SavedView, name: string) => {
      if (!v.serverId) return null;
      try {
        const next = await renameSharedView(organisationId, v.serverId, name);
        let made: SavedView | null = null;
        setViews((all) => {
          const out = replaceShared(all, v.serverId!, next);
          made = out.find((x) => x.serverId === next.id) ?? null;
          return out;
        });
        setError(null);
        return made ?? fromServer([next])[0]!;
      } catch (e) {
        setError(refusalWords(e, 'change'));
        return null;
      }
    },
    [organisationId],
  );

  const remove = useCallback(
    async (v: SavedView) => {
      if (!v.serverId) return false;
      try {
        await deleteSharedView(organisationId, v.serverId);
        setViews((all) => all.filter((x) => x.serverId !== v.serverId));
        setError(null);
        return true;
      } catch (e) {
        setError(refusalWords(e, 'change'));
        return false;
      }
    },
    [organisationId],
  );

  return { views, error, share, rename, remove };
}
