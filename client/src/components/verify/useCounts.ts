// The design's counts (ADR-0094): fetched when a design opens and again whenever the window regains
// focus, so a count finished on a phone shows up at the desk without a reload. A reader holds their
// own; someone with Draw holds every open and finished one. Nothing here touches the design itself.

import { useCallback, useEffect, useMemo, useState } from 'react';

import { ApiRefusal } from '../../api/errors';
import {
  addScan,
  decideCount,
  fetchCount,
  fetchCounts,
  fetchVerified,
  finishCount,
  startCount,
  type CountView,
  type ScanBucket,
  type ScanView,
  type ScopeKind,
} from '../../api/counts';
import { verifiedMap, type VerifiedMap } from '../inventory/lastVerified';

export type Refused = { refused: string; conflict?: boolean };

export interface CountsStore {
  list: readonly CountView[];
  /** True once the list has come back at least once. */
  loaded: boolean;
  /**
   * When an accepted count last found each node, and by whom (ADR-0094 decision 7), or null until it has
   * come back (or if this person may not read it), so "never" is never claimed from a list that did not load.
   * Read once for the design and again after a count is accepted.
   */
  verified: VerifiedMap | null;
  refresh(): Promise<void>;
  start(scope: { scopeKind: ScopeKind; scope: string }): Promise<Refused | CountView>;
  get(id: string): Promise<Refused | CountView>;
  scan(count: Pick<CountView, 'id'>, scan: { read: string; bucket: ScanBucket; node?: string }): Promise<Refused | ScanView>;
  finish(count: Pick<CountView, 'id' | 'version'>): Promise<Refused | CountView>;
  decide(count: Pick<CountView, 'id' | 'version'>, verb: 'accept' | 'dismiss'): Promise<Refused | CountView>;
}

/** The sentence for a refusal or a failed request. A request that never got an answer is the phone with no signal. */
export function refusalWords(e: unknown, fallback: string): Refused {
  if (e instanceof ApiRefusal) {
    if (e.status === 403) return { refused: 'You do not have permission to do that here.' };
    if (e.status === 409) return { refused: 'Someone else changed this count first.', conflict: true };
    return { refused: e.message && e.message !== 'refused' ? e.message : fallback };
  }
  return { refused: 'Fathom could not be reached. Check the signal and try again. Nothing was kept on this phone.' };
}

export const isRefused = (x: unknown): x is Refused => typeof x === 'object' && x !== null && 'refused' in x;

export function useCounts(organisationId: string, designId: string | undefined): CountsStore {
  const [list, setList] = useState<readonly CountView[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [verified, setVerified] = useState<VerifiedMap | null>(null);

  const refreshVerified = useCallback(async () => {
    if (!designId) return;
    try {
      setVerified(verifiedMap(await fetchVerified(organisationId, designId)));
    } catch {
      // Keep what was read; the column shows nothing rather than "never" until it has been read once.
    }
  }, [organisationId, designId]);

  useEffect(() => {
    setVerified(null);
    void refreshVerified();
  }, [refreshVerified]);

  const refresh = useCallback(async () => {
    if (!designId) return;
    try {
      setList(await fetchCounts(organisationId, designId));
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

  const put = useCallback((made: CountView) => setList((l) => [made, ...l.filter((x) => x.id !== made.id)]), []);

  return useMemo<CountsStore>(
    () => ({
      list,
      loaded,
      verified,
      refresh,
      async start(scope) {
        if (!designId) return { refused: 'No design is open.' };
        try {
          const made = await startCount(organisationId, designId, scope);
          put(made);
          return made;
        } catch (e) {
          return refusalWords(e, 'That count was refused.');
        }
      },
      async get(id) {
        if (!designId) return { refused: 'No design is open.' };
        try {
          return await fetchCount(organisationId, designId, id);
        } catch (e) {
          return refusalWords(e, 'That count could not be opened.');
        }
      },
      async scan(count, scan) {
        if (!designId) return { refused: 'No design is open.' };
        try {
          return await addScan(organisationId, designId, count.id, scan);
        } catch (e) {
          return refusalWords(e, 'That scan was refused.');
        }
      },
      async finish(count) {
        if (!designId) return { refused: 'No design is open.' };
        try {
          const done = await finishCount(organisationId, designId, count);
          put(done);
          return done;
        } catch (e) {
          void refresh();
          return refusalWords(e, 'That count could not be finished.');
        }
      },
      async decide(count, verb) {
        if (!designId) return { refused: 'No design is open.' };
        try {
          const done = await decideCount(organisationId, designId, count, verb);
          put(done);
          // An accepted count is what Last verified is made of.
          if (verb === 'accept') void refreshVerified();
          return done;
        } catch (e) {
          void refresh();
          return refusalWords(e, 'That was refused.');
        }
      },
    }),
    [list, loaded, verified, refresh, refreshVerified, organisationId, designId, put],
  );
}
