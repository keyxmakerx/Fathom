import type { Edge } from '@xyflow/react';
import { useState } from 'react';

import { StableRef } from './idCache';

/** Whether two values hold the same data: arrays and plain objects by their contents, anything else (a function, a
 * Map, a class) by identity. Bounded in depth, so a cycle answers "different" rather than running for ever. */
export function sameData(a: unknown, b: unknown, depth = 0): boolean {
  if (Object.is(a, b)) return true;
  if (depth > 8 || typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
  if (Array.isArray(a)) {
    if (!Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i += 1) if (!sameData(a[i], b[i], depth + 1)) return false;
    return true;
  }
  if (Object.getPrototypeOf(a) !== Object.prototype || Object.getPrototypeOf(b) !== Object.prototype) return false;
  const ka = Object.keys(a);
  if (ka.length !== Object.keys(b).length) return false;
  for (const k of ka) {
    if (!Object.hasOwn(b, k) || !sameData((a as Record<string, unknown>)[k], (b as Record<string, unknown>)[k], depth + 1)) return false;
  }
  return true;
}

/** Items with ids, each handed back as last render's object when it holds the same data, and the same array when
 * every item is. */
export function useStableList<T extends { id: string }>(items: readonly T[]): T[] {
  const [held] = useState(() => ({ refs: new StableRef<T>(), last: [] as T[] }));
  const out = items.map((e) => held.refs.get(e.id, e, sameData));
  held.refs.sweep();
  const same = out.length === held.last.length && out.every((e, i) => e === held.last[i]);
  if (!same) held.last = out;
  return held.last;
}

/** The edges as built, kept as last render's objects where they hold the same data: the drawing builds its edges
 * afresh on each render, and React Flow redraws an edge whose object is new. At estate size that was every cable on a
 * select, a zoom or an edit (#72). Handlers in an edge's data must be steady (`useSteady.ts`) for it to keep its
 * object. */
export function useStableEdges<E extends Edge>(edges: E[]): E[] {
  return useStableList(edges);
}
