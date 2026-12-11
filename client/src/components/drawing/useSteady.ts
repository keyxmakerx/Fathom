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
