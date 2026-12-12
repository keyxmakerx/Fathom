// The monitor's up or down on the canvas (sign-off research-discovery-status, Status A). Pure: each drawn node
// holding a chassis the monitor knows wears a small dot, filled for up, ringed with a word for down, grey when the
// read is old. Nothing here writes the document, and nothing is drawn when no source is read.
import type { Node } from '@xyflow/react';
import type { CSSProperties } from 'react';

import { chassisIdsOf } from '../checks/checksModel';
import { dotTag, type Dot } from '../found/status';
import { addClass, cssString } from './plansMarks';

function classOf(dot: Dot): string {
  if (dot.stale || dot.state === 'unknown') return 'status-dot status-dot--grey';
  return `status-dot status-dot--${dot.state}`;
}

/** The nodes with their dots. The same array, untouched, when there are none. */
export function applyStatus(nodes: Node[], dots: ReadonlyMap<string, Dot> | null): Node[] {
  if (dots == null || dots.size === 0) return nodes;
  return nodes.map((n) => {
    const ids = chassisIdsOf(n);
    // A shelf holds several boxes; each box draws its own dot only when it is its own node.
    if (ids.length !== 1) return n;
    const dot = dots.get(ids[0]!);
    if (!dot) return n;
    const tag = dotTag(dot);
    const style = tag !== null ? ({ ...(n.style as object | undefined), '--status-word': cssString(tag) } as CSSProperties) : n.style;
    return { ...n, className: addClass(n.className, classOf(dot)), style };
  });
}
