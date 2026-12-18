// The one-time note for the Pan tool (sign-off r167, #486 item 3): the first time a rack is dragged with Pan, the
// view moves, and the note says why and how to move the rack. "Got it" puts it away for good (kept in this browser,
// `prefs.ts`, like the canvas wheel choice); a drag with Space held is on purpose and says nothing.

import { useEffect, useState } from 'react';
import { readPref, writePref } from '../../prefs';
import type { CanvasTool } from './CanvasTools';

export const PAN_NOTE_KEY = 'fathom-hint-pan-rack';
/** How far (px) a press on a rack must travel before it counts as a drag. */
export const DRAG_PX = 8;

/** Whether this browser has been told already. */
export function panNoteSeen(): boolean {
  return readPref(PAN_NOTE_KEY) === 'seen';
}

/** Whether a press that began on `target` and travelled `moved` px is a Pan-tool drag of a rack the note is for. */
export function isRackPanDrag(tool: CanvasTool, target: Element | null, moved: number, space: boolean): boolean {
  return tool === 'pan' && !space && moved > DRAG_PX && target?.closest('.react-flow__node-rack') != null;
}

/** Shows the note after the first rack drag with Pan; `dismiss` is "Got it". */
export function usePanRackNote(tool: CanvasTool): { shown: boolean; dismiss: () => void } {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (tool !== 'pan' || panNoteSeen()) return;
    let space = false;
    let start: { x: number; y: number; target: Element | null } | null = null;
    const key = (down: boolean) => (e: KeyboardEvent) => {
      if (e.code === 'Space') space = down;
    };
    const kd = key(true);
    const ku = key(false);
    const onDown = (e: PointerEvent) => {
      start = e.button === 0 && e.target instanceof Element ? { x: e.clientX, y: e.clientY, target: e.target } : null;
    };
    const onMove = (e: PointerEvent) => {
      if (start == null || panNoteSeen()) return;
      if (isRackPanDrag(tool, start.target, Math.hypot(e.clientX - start.x, e.clientY - start.y), space)) {
        start = null;
        setShown(true);
      }
    };
    const onUp = () => {
      start = null;
    };
    window.addEventListener('keydown', kd);
    window.addEventListener('keyup', ku);
    document.addEventListener('pointerdown', onDown, true);
    document.addEventListener('pointermove', onMove, true);
    document.addEventListener('pointerup', onUp, true);
    return () => {
      window.removeEventListener('keydown', kd);
      window.removeEventListener('keyup', ku);
      document.removeEventListener('pointerdown', onDown, true);
      document.removeEventListener('pointermove', onMove, true);
      document.removeEventListener('pointerup', onUp, true);
    };
  }, [tool]);
  const dismiss = () => {
    writePref(PAN_NOTE_KEY, 'seen');
    setShown(false);
  };
  return { shown, dismiss };
}

export function PanRackNote({ onDismiss }: { onDismiss: () => void }) {
  return (
    <div className="drawing-pan-note" role="note" data-testid="pan-rack-note">
      <span>
        You moved the view. To move a rack, choose <strong>Select</strong> (V).
      </span>
      <button type="button" onClick={onDismiss} data-testid="pan-rack-note-ok">
        Got it
      </button>
    </div>
  );
}
