import { useLayoutEffect, useRef, useState } from 'react';

type Handlers = Record<string, (...args: never[]) => unknown>;

/**
 * The same handlers, each under an identity that never changes and calling the latest one given. React Flow hands
 * its handlers to every node it draws, so a handler with a new identity redraws all of them: at 2,100 devices a
 * selection that changed `onNodeClick` cost every node a render (#72).
 */
export function useSteadyHandlers<H extends Handlers>(handlers: H): H {
  const latest = useRef(handlers);
  useLayoutEffect(() => {
    latest.current = handlers;
  });
  const [steady] = useState(() => {
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(handlers)) {
      out[key] = (...args: never[]) => latest.current[key](...args);
    }
    return out as H;
  });
  return steady;
}

/** A Map that starts empty again whenever one of `keys` changes by identity: for answers worked out from them on
 * demand, kept across renders while they hold. */
export function useCacheFor<V>(keys: readonly unknown[]): Map<string, V> {
  const held = useRef<{ keys: readonly unknown[]; map: Map<string, V> } | null>(null);
  const was = held.current;
  if (was == null || was.keys.length !== keys.length || was.keys.some((k, i) => !Object.is(k, keys[i]))) {
    held.current = { keys, map: new Map() };
  }
  return held.current!.map;
}
