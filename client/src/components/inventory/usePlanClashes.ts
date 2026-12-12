// How many other plans meet each plan still to run, for the Maintenance list's Clashes column (#375). The count
// is the engine's (`workClashes`), the same one the plan panel shows; it is asked only while the list is shown.

import { useEffect, useState } from 'react';
import type { Document } from '../../document/model';
import type { Mirror } from '../../engine/mirror';
import { plansToCount } from './planRows';

export function usePlanClashes(withMirror: () => Promise<Mirror>, doc: Document | null, on: boolean): ReadonlyMap<string, number> | null {
  const [counted, setCounted] = useState<Map<string, number> | null>(null);
  useEffect(() => {
    if (!on || doc == null) return undefined;
    let cancelled = false;
    withMirror()
      .then((mirror) => {
        if (cancelled) return;
        const clashes = new Map<string, number>();
        for (const id of plansToCount(doc)) clashes.set(id, mirror.workClashes(id).clashes.length);
        setCounted(clashes);
      })
      // No engine, no count: the column stays blank rather than saying None.
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [withMirror, doc, on]);
  // The last count stands while the next is taken, so an edit does not blank the column.
  return on ? counted : null;
}
