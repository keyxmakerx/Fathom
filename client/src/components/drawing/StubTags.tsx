import type { CSSProperties, MouseEvent } from 'react';
import { useStore } from '@xyflow/react';

import { Popover, PopoverRow } from '../shell/Popover';
import { axisToward, STUB_SHARED_WIDTH_PX, stubRunFor, tagZoom, type Pt, type StubFar, type StubPair } from './stubs';
import { EdgeLabels } from './EdgeLabels';

/** The stub runs of one cable (or bundle) and their tags, at the ends that have one. Each fades out along its
 * run; the tag at its tip names the far end and pans to it. */
export function StubTags({
  id,
  colour,
  width,
  points,
  stubs,
  dirs,
  onPanTo,
  onHover,
}: {
  id: string;
  colour: string;
  width: string;
  points: [Pt, Pt];
  stubs: StubPair;
  /** Each end's own leaving direction; defaults to square toward the other end. */
  dirs?: [{ dx: number; dy: number }, { dx: number; dy: number }];
  onPanTo: (chassisId: string) => void;
  /** Hovering a tag asks for the whole cable to draw. */
  onHover?: (on: boolean) => void;
}) {
  // Tags keep a constant on-screen size; bucketed so only a real zoom change re-renders.
  const zoom = useStore((st) => tagZoom(st.transform[2]));
  const runs = points.flatMap((p, i) => {
    const stub = stubs[i];
    if (stub == null) return [];
    // Where the drawing chose for it to leave (toward the nearer end of its rack), or along the cable's own lead.
    const from = stub.out ?? p;
    const d = stub.out != null ? { dx: 0, dy: stub.out.dir } : (dirs?.[i] ?? axisToward(p, points[1 - i]!));
    const run = stubRunFor(from, d, stub.frame, zoom);
    const tip = { x: run.end.x + (stub.nudge?.dx ?? 0), y: run.end.y + (stub.nudge?.dy ?? 0) };
    return [{ i, from, ...run, tip, d2: d, stub }];
  });
  return (
    <>
      <defs>
        {runs.map((r) => (
          <linearGradient key={r.i} id={`stub-fade-${id}-${r.i}`} gradientUnits="userSpaceOnUse" x1={r.from.x} y1={r.from.y} x2={r.end.x} y2={r.end.y}>
            <stop offset="0" stopColor={colour} />
            <stop offset="1" stopColor={colour} stopOpacity="0" />
          </linearGradient>
        ))}
      </defs>
      {runs.map((r) => (
        <path key={r.i} d={r.d} fill="none" stroke={`url(#stub-fade-${id}-${r.i})`} strokeWidth={r.stub.shared === true ? `${STUB_SHARED_WIDTH_PX}px` : width} strokeLinecap="butt" className="drawing-stub__run" />
      ))}
      <EdgeLabels>
        {runs.map((r) => {
          if (r.stub.noTag === true) return null;
          const hang = `${r.d2.dx > 0 ? '0%' : r.d2.dx < 0 ? '-100%' : '-50%'}, ${r.d2.dy > 0 ? '0%' : r.d2.dy < 0 ? '-100%' : '-50%'}`;
          const at = { fontSize: `${12 / zoom}px`, transform: `translate(${hang}) translate(${r.tip.x}px, ${r.tip.y}px)` };
          // A tag for several far ends opens them as a list; each entry pans to its own.
          if (r.stub.many != null)
            return (
              <ManyTag key={r.i} id={id} text={r.stub.text} fars={r.stub.many} onPanTo={onPanTo} zoom={zoom} transform={`translate(${r.tip.x}px, ${r.tip.y}px) scale(${1 / zoom}) translate(${hang})`} />
            );
          return (
            <button
              key={r.i}
              type="button"
              className="drawing-stub__tag nodrag nopan"
              style={at}
              data-stub-for={id}
              onMouseEnter={() => (onHover != null ? hoverUntilLeft(id, onHover) : undefined)}
              onClick={(event: MouseEvent) => {
                event.stopPropagation();
                onPanTo(r.stub.panTo);
              }}
            >
              {r.stub.text}
            </button>
          );
        })}
      </EdgeLabels>
    </>
  );
}

/** A tag for several far ends, in the shell's own popover: a press lists them, and an entry pans there. Drawn at
 * screen size (scaled against the zoom), so the list reads as every other popover does. */
function ManyTag({ id, text, fars, onPanTo, zoom, transform }: { id: string; text: string; fars: readonly StubFar[]; onPanTo: (chassisId: string) => void; zoom: number; transform: string }) {
  // `--stub-zoom` keeps the tag's own padding and border the size every other tag's are, as `packStubTags` spaces them.
  return (
    <div className="drawing-stub__many nodrag nopan" style={{ transform, '--stub-zoom': zoom } as CSSProperties}>
      <Popover
        renderTrigger={({ open, triggerProps, triggerRef }) => (
          <button
            type="button"
            className="drawing-stub__tag drawing-stub__tag--many"
            aria-pressed={open}
            data-stub-for={id}
            ref={(el) => {
              triggerRef.current = el;
            }}
            {...triggerProps}
            onClick={(event: MouseEvent) => {
              event.stopPropagation();
              triggerProps.onClick();
            }}
          >
            {text}
          </button>
        )}
      >
        {fars.map((far) => (
          <PopoverRow key={far.panTo} onSelect={() => onPanTo(far.panTo)}>
            {far.text}
          </PopoverRow>
        ))}
      </Popover>
    </div>
  );
}

/** Pointing at a tag lights its cable, which then draws whole with its tags drawn again: the tag under the pointer
 * is a new element, and the old one's leave never comes. So the light goes out on the first pointer move that is
 * not over one of this cable's tags, wherever the tags are by then. */
function hoverUntilLeft(id: string, onHover: (on: boolean) => void): void {
  onHover(true);
  const move = (e: PointerEvent) => {
    const tag = e.target instanceof Element ? e.target.closest('[data-stub-for]') : null;
    if (tag?.getAttribute('data-stub-for') === id) return;
    window.removeEventListener('pointermove', move, true);
    onHover(false);
  };
  window.addEventListener('pointermove', move, true);
}
