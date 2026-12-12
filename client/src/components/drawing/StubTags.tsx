import type { MouseEvent } from 'react';
import { useStore } from '@xyflow/react';

import { axisToward, stubRunFor, tagZoom, type Pt, type StubPair } from './stubs';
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
        <path key={r.i} d={r.d} fill="none" stroke={`url(#stub-fade-${id}-${r.i})`} strokeWidth={width} strokeLinecap="butt" className="drawing-stub__run" />
      ))}
      <EdgeLabels>
        {runs.map((r) => {
          if (r.stub.noTag === true) return null;
          const at = { fontSize: `${12 / zoom}px`, transform: `translate(${r.d2.dx > 0 ? '0%' : r.d2.dx < 0 ? '-100%' : '-50%'}, ${r.d2.dy > 0 ? '0%' : r.d2.dy < 0 ? '-100%' : '-50%'}) translate(${r.tip.x}px, ${r.tip.y}px)` };
          // A tag for several far ends pans to none of them; its title lists them.
          if (r.stub.many != null)
            return (
              <span key={r.i} className="drawing-stub__tag drawing-stub__tag--many" style={at} title={r.stub.many.join('\n')} data-stub-for={id}>
                {r.stub.text}
              </span>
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
