// Browser Back and Forward between places: Home's tabs, a design's canvas and Inventory, the account
// screen. Each move to another place pushes one history entry tagged with an id, and Back puts back the
// place that id names. Places are kept in this page's memory only, so a reload or another sign-in never
// brings one back; an entry whose id is unknown is left alone. Inventory's own entries (useListState)
// carry the tag of the place they were pushed in, so Back walks those first.

import { useEffect, useRef } from 'react';

const KEY = 'fathomWhere';

/** The place tag on a history entry's state, if it has one. */
export function whereOf(state: unknown): string | undefined {
  const v = (state as Record<string, unknown> | null)?.[KEY];
  return typeof v === 'string' ? v : undefined;
}

/** `state` with the current entry's place tag carried over, for a push or replace within one place. */
export function withWhere<T extends object>(state: T | null, from: unknown = typeof window === 'undefined' ? null : window.history.state): T | Record<string, string> {
  const id = whereOf(from);
  if (id === undefined) return state ?? {};
  return { ...(state ?? {}), [KEY]: id };
}

let counter = 0;
// Ids from an earlier load of this page never match one of this load's.
const PAGE = Math.random().toString(36).slice(2, 8);

/**
 * Keeps the browser's history in step with `where`. `keyOf` says when two values are the same place
 * (details such as a renamed design are not a move). `restore` is called on Back or Forward with the
 * place that entry was left on. A change of `resetOn` (the signed-in session) forgets every place.
 */
export function useWhereHistory<W>(where: W, keyOf: (w: W) => string, restore: (w: W) => void, resetOn: unknown): void {
  const places = useRef(new Map<string, W>());
  const lastKey = useRef<string | null>(null);
  const restoreRef = useRef(restore);
  const keyOfRef = useRef(keyOf);
  const whereRef = useRef(where);
  useEffect(() => {
    restoreRef.current = restore;
    keyOfRef.current = keyOf;
    whereRef.current = where;
  });

  useEffect(() => {
    places.current.clear();
  }, [resetOn]);

  const key = keyOf(where);
  // The entry we are on keeps the latest copy of its place, so Back to it opens the design as it is now.
  useEffect(() => {
    const id = whereOf(window.history.state);
    const held = id === undefined ? undefined : places.current.get(id);
    if (id !== undefined && held !== undefined && keyOfRef.current(held) === key) places.current.set(id, where);
  });

  useEffect(() => {
    if (key === lastKey.current) return;
    const id = `${PAGE}-${++counter}`;
    places.current.set(id, whereRef.current);
    const state: unknown = window.history.state;
    // The first place, or an entry someone just pushed for this move (a link into Inventory), is
    // tagged where it stands; any other move is a new entry.
    if (lastKey.current === null || whereOf(state) === undefined) {
      window.history.replaceState({ ...((state as object | null) ?? {}), [KEY]: id }, '', window.location.href);
    } else {
      window.history.pushState({ [KEY]: id }, '', window.location.href);
    }
    lastKey.current = key;
  }, [key]);

  useEffect(() => {
    const onPop = (event: PopStateEvent) => {
      const id = whereOf(event.state);
      const place = id === undefined ? undefined : places.current.get(id);
      if (place === undefined) return;
      const k = keyOfRef.current(place);
      if (k === lastKey.current) return;
      lastKey.current = k;
      restoreRef.current(place);
    };
    window.addEventListener('popstate', onPop);
    return () => window.removeEventListener('popstate', onPop);
  }, []);
}

/** The app's view, as far as a place goes: Home, or a design opened at one of its places. */
type PlaceView = { kind: 'home' } | { kind: 'place'; place: string; organisation: { organisationId: string }; design: { designId: string }; openDevice?: string };
interface Places<V extends PlaceView, T extends string> {
  view: V;
  homeTab: T;
  accountOpen: boolean;
}

/** Which place this is: a renamed design or an opened device is not a move. */
export function placeKey(w: Places<PlaceView, string>): string {
  const at = w.view.kind === 'place' ? `${w.view.organisation.organisationId}/${w.view.design.designId}/${w.view.place}` : `home/${w.homeTab}`;
  return w.accountOpen ? `${at}+account` : at;
}

/** App's Back and Forward: Home's tabs, a design's places and the account screen. A device opened there is not reopened. */
export function usePlaceHistory<V extends PlaceView, T extends string>(at: Places<V, T>, put: { setView: (v: V) => void; setHomeTab: (t: T) => void; setAccountOpen: (open: boolean) => void }, resetOn: unknown): void {
  useWhereHistory(at, placeKey, (w) => {
    put.setView(w.view.kind === 'place' ? { ...w.view, openDevice: undefined } : w.view);
    put.setHomeTab(w.homeTab);
    put.setAccountOpen(w.accountOpen);
  }, resetOn);
}
