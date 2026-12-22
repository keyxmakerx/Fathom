import type { Edge, EdgeProps } from '@xyflow/react';

import { bandWidthPx, type Bundle } from './bundles';
import { SHEATH_VAR } from './sheath';
import type { PortPoint } from './cableEnds';
import { pointAlong, polylineLength } from './cableRoute';
import { cableShape, FadedTips } from './cableShape';
import { useLive, useLiveStore } from './liveStore';
import { PlanEdgeTag } from './PlanGhostEdge';
import { TONE_COLOUR, type PlanEdgeMark } from './plansMarks';
import { StubTags } from './StubTags';
import type { StubPair } from './stubs';

export interface BundleEdgeData extends Record<string, unknown> {
  bundle: Bundle;
  /** Set while an open plan touches a cable in this band: its stage colour and tag. */
  planMark?: PlanEdgeMark;
  /** While "It's down" runs (ADR-0061): the band draws in ink. */
  troubleInk?: boolean;
  /** True while this bundle is fanned open (`Drawing.tsx`'s own hover
   * state) — the band itself draws invisible (its members draw instead,
   * each a real `CableEdge`) but keeps its generous hit path mounted, so
   * leaving the same region it occupied while collapsed is what folds the
   * fan back — UI-SPEC #2: "then it folds back on leave." */
  fanned: boolean;
  onFan: (key: string | null) => void;
  /** Where the band meets each device: the mean of its members' ports there. */
  ends?: [PortPoint | null, PortPoint | null];
  /** Where the line starts and ends when neither end has a port box (rear ports): each device's own anchor, worked out
   * at layout, so the band can hang on its racks' reaches (`rackReach.ts`) and still start where it always did. */
  anchors?: [{ x: number; y: number }, { x: number; y: number }];
  /** Far apart: stubs with tags naming each far end, as a lone cable's. */
  stub?: StubPair;
  /** One of a stubbed cable's two edges, the one that draws only its stub, even while lit (`stubEdges.ts`). */
  stubOnly?: boolean;
  onPanTo?: (chassisId: string) => void;
  /** Pointing at a stub's tag lights the band as pointing at one of its cables does, so it draws whole. */
  onHoverChange?: (cableId: string | null) => void;
  /** Both ends in one rack: the band draws a single cable's width (`bandWidthPx`). */
  oneRack?: boolean;
}

export type BundleEdgeType = Edge<BundleEdgeData, 'bundle'>;

/**
 * The collapsed band — `docs/UI-SPEC.md` #1: "cables sharing both ends draw
 * as one band whose width grows with the count and carries a `×n` badge."
 * The badge is ink text in a hairline box (never a sheath colour: a band
 * mixes sheaths, so nothing here pretends to be one cable's colour) —
 * `Main.dc.html`'s own reading of "the only way a risk colour appears" (a
 * different UI-SPEC line, about `single-fed`) generalised the same way: a
 * badge's box is always ink-on-page, never a sheath, never a risk colour.
 */
export function BundleEdge({ sourceX: handleSourceX, sourceY: handleSourceY, targetX: handleTargetX, targetY: handleTargetY, data }: EdgeProps<BundleEdgeType>) {
  const [sourceX, sourceY] = data?.anchors != null ? [data.anchors[0].x, data.anchors[0].y] : [handleSourceX, handleSourceY];
  const [targetX, targetY] = data?.anchors != null ? [data.anchors[1].x, data.anchors[1].y] : [handleTargetX, handleTargetY];
  // Read live rather than through `data`, so a hover elsewhere never
  // rebuilds this bundle's edge — ahead of the `!data` guard so the hook always runs.
  const dimmed = useLive((s) =>
    data
      ? (s.litCableId != null && !data.bundle.members.some((m) => s.litCableIdSet.has(m.id))) ||
        (s.keyCableIds != null && !data.bundle.members.some((m) => s.keyCableIds!.has(m.id)))
      : false,
  );
  const style = useLive((s) => s.cableStyle);
  const colourMode = useLive((s) => s.cableColour);
  const bundleLit = useLive((s) => (data ? data.bundle.members.some((m) => s.litCableIdSet.has(m.id)) : false));
  const pointedAt = useLive((s) => (data ? data.bundle.members.some((m) => m.id === s.hoveredCableId) : false));
  const store = useLiveStore();
  if (!data) return null;
  const { bundle, fanned, onFan } = data;
  // A band draws in the person's cable style too; cable-tied bands run square, as a lone tied cable does.
  const shape = cableShape({
    style: style === 'tied' ? 'square' : style,
    id: bundle.key,
    kind: bundle.kind,
    ends: data.ends,
    source: { x: sourceX, y: sourceY },
    target: { x: targetX, y: targetY },
  });
  const { d, leads } = shape;
  const count = bundle.members.length;
  // One shared sheath draws the band in it (Zoom B); a mix draws grey.
  const sheaths = new Set(bundle.members.map((m) => m.sheath ?? 'grey'));
  const plain = colourMode === 'pointed' && !pointedAt && !bundleLit && data.troubleInk !== true;
  const bandColour = data.troubleInk === true ? 'var(--ink)' : plain ? 'var(--cable-plain)' : sheaths.size === 1 ? SHEATH_VAR[[...sheaths][0]!] : 'var(--sheath-grey)';
  const width = bandWidthPx(count, data.oneRack === true);
  const mid = pointAlong(shape.points, polylineLength(shape.points) / 2);
  const midX = mid.x;
  const midY = mid.y;
  const opacity = dimmed ? 'var(--phantom)' : 1;

  // Far apart or off screen: stubs; while a tag is pointed at, or a member is lit, the whole band draws too.
  const stubTags =
    data.stub != null && leads != null && data.onPanTo != null ? (
      <StubTags
        id={bundle.key}
        colour={bandColour}
        width={`${width}px`}
        points={[leads.a, leads.b]}
        dirs={[{ dx: 0, dy: leads.a.dir }, { dx: 0, dy: leads.b.dir }]}
        stubs={data.stub}
        onPanTo={data.onPanTo}
        onHover={(on) => data.onHoverChange?.(on ? bundle.members[0]!.id : null)}
      />
    ) : null;
  if (stubTags != null && ((!pointedAt && !bundleLit) || data.stubOnly === true)) {
    return (
      <g className="drawing-bundle drawing-bundle--stub" data-bundle-key={bundle.key} style={{ opacity }}>
        {stubTags}
      </g>
    );
  }

  return (
    <g
      className="drawing-bundle"
      data-bundle-key={bundle.key}
      style={{ opacity, cursor: 'pointer' }}
      onMouseEnter={() => {
        // On a port or a device on a wall the pointer is that thing's, not the band's over it (`cableYield.ts`).
        if (!store.getState().cablesYield) onFan(bundle.key);
      }}
      onMouseLeave={() => onFan(null)}
    >
      {!fanned && (
        <>
          {data.planMark != null && (
            <path d={d} fill="none" stroke={TONE_COLOUR[data.planMark.tone]} strokeWidth={width + 6} strokeLinecap="round" className="plan-mark__wash" />
          )}
          {style === 'faded' && !pointedAt ? (
            <FadedTips id={bundle.key} d={d} points={shape.points} colour={bandColour} width={`${width}px`} />
          ) : (
            <path d={d} fill="none" stroke={bandColour} strokeWidth={width} strokeLinecap="round" className="drawing-bundle__band" />
          )}
          {data.planMark != null && <PlanEdgeTag x={midX} y={midY - 16} mark={data.planMark} />}
          <g transform={`translate(${midX}, ${midY})`} className="drawing-bundle__badge">
            <rect x={-11} y={-7} width={22} height={14} className="drawing-bundle__badge-box" />
            <text textAnchor="middle" dominantBaseline="central" className="drawing-bundle__badge-text">
              &times;{count}
            </text>
          </g>
        </>
      )}
      {/* Generous invisible hit path, mounted whether fanned or not — this
          is what `onMouseEnter`/`onMouseLeave` above actually listen on, so
          the fan opens and folds off the same region regardless of which
          visual (band or members) currently occupies it. */}
      <path d={d} fill="none" stroke="transparent" strokeWidth={Math.max(width + 12, 18)} pointerEvents="stroke" />
      {stubTags}
    </g>
  );
}
