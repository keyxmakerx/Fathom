// The Diagram view's camera, shared by both its arrangements (By cable in `DiagramDrawing.tsx`, By network in
// `NetworkDrawing.tsx`, ADR-0095): fit on arrival and on the bar's Fit, follow the bar's zoom, the Views menu's
// handle, what the wheel does, the zoom band, and Escape clearing the selection.

import { useCallback, useEffect, useRef, useState } from 'react';
import { useReactFlow, type OnMove } from '@xyflow/react';

import { useCameraHub, type CameraHub } from './camera';
import { useWheelMode } from './canvasPrefs';
import { zoomBandAt } from './geometry';
import { escapeClears } from './nodeKey';
import { useSettledView } from './settledView';
import { openAbove } from '../shell/clickAnswer';
import { isTypingTarget } from '../shell/shortcuts';

export interface DiagramCameraInput<S> {
  zoom: number;
  onZoomChange: (zoom: number) => void;
  fitRequest?: number;
  cameraHub?: CameraHub;
  /** Escape clears it while something is selected. */
  selected: S | null;
  onSelect: (selection: null) => void;
}

/** Call inside a `ReactFlowProvider`. */
export function useDiagramCamera<S>({ zoom, onZoomChange, fitRequest, cameraHub, selected, onSelect }: DiagramCameraInput<S>) {
  const rf = useReactFlow();
  const settled = useSettledView();
  const { settle } = settled;
  const [band, setBand] = useState(() => zoomBandAt(Math.max(zoom, 1)));

  // The bar's Fit button and its zoom percentage, as the Rack look obeys them.
  const prevFit = useRef(fitRequest);
  useEffect(() => {
    if (fitRequest == null || fitRequest === prevFit.current) return;
    prevFit.current = fitRequest;
    void rf.fitView({ padding: 0.15, duration: 300 });
  }, [fitRequest, rf]);
  useEffect(() => {
    void rf.fitView({ padding: 0.15 });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once on mount
  }, []);
  // Follows the bar's zoom about the pane centre; skipped on mount, where the
  // fit above wins over the zoom the Rack look left behind.
  const zoomMounted = useRef(false);
  useEffect(() => {
    if (!zoomMounted.current) {
      zoomMounted.current = true;
      return;
    }
    if (Math.round(rf.getZoom() * 100) === zoom) return;
    void rf.zoomTo(zoom / 100);
  }, [zoom, rf]);
  useCameraHub(cameraHub);

  // Escape clears the selection, as it does in the Canvas look and as the shortcuts sheet says. It once did
  // nothing here. What goes first is `escapeClears`; a copy left to fade (`ghost.ts`) is not up.
  useEffect(() => {
    if (selected == null) return undefined;
    const onKey = (event: KeyboardEvent) => {
      const up = {
        above: openAbove(),
        peek: document.querySelector('.port-peek:not([data-ghost])') != null,
        card: document.querySelector('.quick-card:not([data-ghost])') != null,
        typing: isTypingTarget(document.activeElement),
      };
      if (escapeClears(event, up)) onSelect(null);
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [selected, onSelect]);

  const [wheel, setWheel] = useWheelMode('zoom');
  const handleMove: OnMove = useCallback((_e, vp) => setBand(zoomBandAt(Math.round(vp.zoom * 1000) / 10)), []);
  const handleMoveEnd: OnMove = useCallback(
    (_e, vp) => {
      settle(vp);
      const pct = Math.round(vp.zoom * 100);
      if (pct !== zoom) onZoomChange(pct);
    },
    [zoom, onZoomChange, settle],
  );
  return { rf, settled, band, wheel, setWheel, handleMove, handleMoveEnd };
}
