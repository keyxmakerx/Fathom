// Work in other designs on the devices the open plan could touch (sign-off r105 part 2), from the server's estate
// index. The engine answers this design; this asks for the rest when a plan opens and again once the index has caught
// up with a change (it rebuilds a few seconds after a design goes quiet).
import { useEffect, useRef, useState } from 'react';

import { NO_ELSEWHERE, type ClashesAnswer } from '../../api/workClashes';
import type { Document } from '../../document/model';

/** A little longer than the index's own quiet time (`estate::QUIET`, 5 s), so a change is in before we ask. */
export const ELSEWHERE_WAIT_MS = 7000;
/** How many times one change asks again while the server says the design is still being read. */
const TRIES = 3;

export function useElsewhereClashes(
  load: ((planId: string) => Promise<ClashesAnswer>) | undefined,
  planId: string | null,
  stage: string | null,
  doc: Document | null,
): ClashesAnswer {
  const [answer, setAnswer] = useState<ClashesAnswer>(NO_ELSEWHERE);
  const loader = useRef(load);
  loader.current = load;
  const open = planId != null && (stage === 'planned' || stage === 'doing');
  const shown = useRef<string | null>(null);

  useEffect(() => {
    const ask = loader.current;
    if (!open || ask == null || planId == null) {
      shown.current = null;
      setAnswer(NO_ELSEWHERE);
      return undefined;
    }
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    // A plan just opened is asked at once; a change to it waits for the index.
    const fresh = shown.current !== planId;
    shown.current = planId;
    const run = (left: number) => {
      ask(planId).then(
        (a) => {
          if (!live) return;
          setAnswer(a);
          if (a.behind && left > 1) timer = setTimeout(() => run(left - 1), ELSEWHERE_WAIT_MS);
        },
        // Could not ask: say nothing rather than something stale about another design.
        () => live && setAnswer(NO_ELSEWHERE),
      );
    };
    if (fresh) setAnswer(NO_ELSEWHERE);
    timer = setTimeout(() => run(TRIES), fresh ? 0 : ELSEWHERE_WAIT_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [open, planId, doc]);

  return answer;
}
