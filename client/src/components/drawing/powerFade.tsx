// The Power lens on the canvas (MOD-7, sign-off r-model-gaps, approved 2026-12-09). With the lens lit and a device
// selected, everything outside its power chain takes the phantom fade a Checks Show uses: select a UPS and what it
// does not feed greys out; select any other device and the boxes feeding it stay lit. A lens never moves or hides a
// box (ADR-0047 §1). The place that knows the selection provides the keys (`powerChain.ts`'s `powerLensKeys`).
import { createContext, useContext, useMemo } from 'react';
import type { Edge, Node } from '@xyflow/react';

import { matchShown } from '../checks/checksModel';
import { useChecksApi } from '../checks/checksStore';

/** Device, chassis and cable ids the Power lens keeps lit, or a relational filter shown on the canvas (d48,
 * `FilterOnCanvas.tsx`); null when neither is. The lens wins while it has keys. */
export const PowerLensContext = createContext<ReadonlySet<string> | null>(null);

const withFade = <T extends { className?: string; data?: unknown }>(item: T): T => ({
  ...item,
  className: item.className ? `${item.className} checks-faded` : 'checks-faded',
  data: { ...(item.data as object | undefined), checksFaded: true },
});

/** The same arrays, untouched, unless the Power lens has keys. */
export function usePowerFade(nodes: Node[], edges: Edge[]): { nodes: Node[]; edges: Edge[] } {
  const keys = useContext(PowerLensContext);
  const checks = useChecksApi();
  return useMemo(() => {
    if (keys == null) return { nodes, edges };
    const canon = checks?.store.get().canon ?? ((id: string) => id);
    const all = new Set<string>(keys);
    for (const k of keys) all.add(canon(k));
    const { nodeIds, edgeIds } = matchShown(nodes, edges, all, canon);
    return {
      nodes: nodes.map((n) => (nodeIds.has(n.id) || n.type === 'rack' ? n : withFade(n))),
      edges: edges.map((e) => (edgeIds.has(e.id) ? e : withFade(e))),
    };
  }, [keys, checks, nodes, edges]);
}
