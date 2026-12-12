import { useEffect, useState } from 'react';

import { initialsOf } from './initials';

/**
 * The signed-in person's own display name, for the letters in the bar's account square (UI review r1, H7).
 *
 * The name is the server's (`GET /credentials/name`); the letters come from it by `initialsOf`, the server's own
 * rule. It is remembered in this browser per address, so a page that opens before the answer arrives already shows
 * the right letters, and every screen that knows the name newer (the account page after a save, the canvas once
 * the live session has said it) tells this one, so they never disagree.
 */
const KEY = 'fathom.ownName';
const known = new Map<string, string>();
const listeners = new Set<() => void>();
let loaded = false;

function store(): Storage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

function load(): void {
  if (loaded) return;
  loaded = true;
  try {
    const raw = store()?.getItem(KEY);
    const parsed: unknown = raw == null ? null : JSON.parse(raw);
    if (parsed != null && typeof parsed === 'object') {
      for (const [address, name] of Object.entries(parsed as Record<string, unknown>)) {
        if (typeof name === 'string' && name.trim() !== '') known.set(address, name);
      }
    }
  } catch {
    /* unreadable: the address stands in until the server answers */
  }
}

/** The name remembered for `address`, or null before anything has said it. */
export function ownName(address: string): string | null {
  load();
  return known.get(address) ?? null;
}

/** Say what the server says `address`'s name is now. */
export function rememberOwnName(address: string, name: string): void {
  if (address === '' || name.trim() === '') return;
  load();
  if (known.get(address) === name) return;
  known.set(address, name);
  try {
    store()?.setItem(KEY, JSON.stringify(Object.fromEntries(known)));
  } catch {
    /* a browser with no storage still shows the right letters while the page lives */
  }
  for (const listener of listeners) listener();
}

/** The letters for `address`: from its remembered name, or from the address itself, which is where every name
 * starts. One rule, `initialsOf`, either way. */
export function ownInitials(address: string): string {
  return initialsOf(ownName(address) ?? address);
}

/**
 * `ownInitials(address)`, kept current. With `fetchName` it also asks the server once for this address, so a name
 * changed in another browser arrives here too.
 */
export function useOwnInitials(address: string, fetchName?: () => Promise<string>): string {
  const [, setTick] = useState(0);
  useEffect(() => {
    const listener = () => setTick((n) => n + 1);
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  }, []);
  useEffect(() => {
    if (fetchName === undefined || address === '') return;
    let cancelled = false;
    fetchName().then(
      (name) => {
        if (!cancelled) rememberOwnName(address, name);
      },
      () => undefined,
    );
    return () => {
      cancelled = true;
    };
    // Asked once per address: `fetchName` is a fresh closure on every render of the caller.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [address, fetchName === undefined]);
  return ownInitials(address);
}

/** Test seam: forget everything remembered. */
export function forgetOwnNames(): void {
  known.clear();
  loaded = false;
  try {
    store()?.removeItem(KEY);
  } catch {
    /* nothing to forget */
  }
}
