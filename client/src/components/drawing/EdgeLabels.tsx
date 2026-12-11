import { useStore, type ReactFlowState } from '@xyflow/react';
import type { ReactNode } from 'react';
import { createPortal } from 'react-dom';

const layers = new WeakMap<HTMLElement, Element>();

/** The pane's label layer, looked up once per pane. */
function labelLayer(s: ReactFlowState): Element | null {
  const pane = s.domNode;
  if (pane == null) return null;
  let layer = layers.get(pane);
  if (layer == null) {
    layer = pane.querySelector('.react-flow__edgelabel-renderer') ?? undefined;
    if (layer != null) layers.set(pane, layer);
  }
  return layer ?? null;
}

/** React Flow's `EdgeLabelRenderer`, which searches the whole page for its layer on every change to the canvas, once
 * for each cable that draws a label: seconds at estate size (#72). Here the layer is found once. */
export function EdgeLabels({ children }: { children: ReactNode }) {
  const layer = useStore(labelLayer);
  return layer == null ? null : createPortal(children, layer);
}
