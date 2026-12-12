// How many things on Admin › Health need the signed-in server admin (ADR-0108). The console writes it as it
// loads; the bar's Admin pill reads it and fills amber with the count. Nothing is fetched for it: an account
// without operator custody cannot read Health, and its pill stays outlined.

import { useSyncExternalStore } from 'react';

let count = 0;
const listeners = new Set<() => void>();

export function setAdminAttention(n: number): void {
  if (n === count) return;
  count = n;
  for (const l of listeners) l();
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}

export function useAdminAttention(): number {
  return useSyncExternalStore(subscribe, () => count, () => 0);
}
