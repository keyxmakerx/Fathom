// The Diagram view's By network arrangement (ADR-0095, card d42). The same boxes as By cable, hung from a band
// per network: each VLAN, each subnet with no VLAN, each VPN mesh, and each Docker network as a short band under
// its host. One ink line per interface, a dot on each band it is on; a trunk is one line through several. The
// geometry is `networkLayout.ts`'s; the box is By cable's own (`DiagramBoxNode`); the camera is shared
// (`diagramCamera.ts`). A box is placed by hand here only, and only by someone who may change the design.

import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent } from 'react';
import { Background, ReactFlow, ReactFlowProvider, useViewport, type Node, type NodeProps, type OnNodeDrag } from '@xyflow/react';
import '@xyflow/react/dist/base.css';
import '../../styles/drawing.css';

import type { Document } from '../../document/model';
import type { NetworksDerived } from '../../document/networks-derive';
import type { OverlayView } from '../../document/overlays';
import type { ClosetView, Selection } from './contract';
import { layoutDiagram } from './diagram';
import { DiagramBoxNode, type BoxData } from './DiagramDrawing';
import { useDiagramCamera } from './diagramCamera';
import type { CameraHub } from './camera';
import { CanvasMiniMap } from './CanvasMiniMap';
import { CanvasTools } from './CanvasTools';
import { dragLost, pointerAt } from './dragLost';
import { DIAGRAM_MAX_ZOOM, MIN_ZOOM, U_PX } from './geometry';
import { layoutNetworks, type NetBand, type NetLayout, type NetLine } from './networkLayout';
import type { LinksMarks } from './linksLens';
import { TRUNK_MIN_W } from './linksLens';
import { OverlayCard } from './OverlayLayer';
import { ownPress } from './ownPress';
import { usePowerFade } from './powerFade';
import type { RoutingMarks } from './routingLens';
import { enterOn, KEYS_SAID } from './nodeKey';
import { SAID_AS, looseDeviceSays } from './thingSays';
import { CollabLayer } from '../collab/CollabLayer';
import { usePhone } from '../phone/usePhone';
import { canvasToolRow } from '../shell/CanvasBar';

export interface NetworkDrawingProps {
  doc: Document;
  view: ClosetView;
  derived: NetworksDerived;
  /** Every VPN mesh in the design (`listOverlays`): each is a band here, whatever the VPNs layer says. */
  overlays: readonly OverlayView[];
  spots: ReadonlyMap<string, { x: number; y: number }>;
  selected: Selection | null;
  onSelect: (selection: Selection | null) => void;
  /** The selected band (`NetBand.key`), or null. */
  bandKey: string | null;
  onBand: (key: string | null) => void;
  /** Present when the person may change the design: a box dropped here is placed in this arrangement. */
  onPlace?: (moves: { id: string; x: number; y: number }[]) => void;
  hostnameOf: (deviceId: string) => string;
  zoom: number;
  onZoomChange: (zoom: number) => void;
  fitRequest?: number;
  cameraHub?: CameraHub;
  minimap?: boolean;
  /** The Links lens: VLAN bands and access lines in their VLAN's colour, a trunk hollow. */
  links?: LinksMarks;
  /** The Routing lens: its words on the boxes. */
  routing?: RoutingMarks;
}

interface InkData extends Record<string, unknown> {
  layout: NetLayout;
  ox: number;
  oy: number;
  bandKey: string | null;
  slots: ReadonlyMap<number, number>;
  onBand: (key: string) => void;
}

interface ContainerData extends Record<string, unknown> {
  name: string;
  detail: string;
}

/** Corner ticks round a selected band: its title and its rule (UI-SPEC "Look": selection is four corner ticks). */
const TICK = 8;
const TITLE_UP = 12;
/** A band's name sits in a gutter left of where its rule starts, so no line ever crosses it. */
export const LABEL_GUTTER = 280;

function bandColour(b: NetBand, slots: ReadonlyMap<number, number>): string {
  const slot = b.vlanId != null ? slots.get(b.vlanId) : undefined;
  return slot != null ? `var(--vlan-${slot})` : 'var(--ink)';
}

function lineStroke(l: NetLine, slots: ReadonlyMap<number, number> | null): { colour: string; hollow: boolean } {
  if (slots == null || l.vlanIds.length === 0) return { colour: 'var(--ink)', hollow: false };
  if (l.vlanIds.length > 1) return { colour: 'var(--ink)', hollow: true };
  const slot = slots.get(l.vlanIds[0]!);
  return { colour: slot != null ? `var(--vlan-${slot})` : 'var(--ink)', hollow: false };
}

/** Bands, lines and dots, in one picture under the boxes. Only a band answers a press. */
function InkNode({ data, width, height }: NodeProps<Node<InkData, 'netInk'>>) {
  const { layout, ox, oy, bandKey, slots, onBand } = data;
  const lit = bandKey != null ? (layout.members.get(bandKey) ?? new Set<string>()) : null;
  const coloured = slots.size > 0 ? slots : null;
  const press = (key: string) => (event: ReactMouseEvent) => {
    ownPress(event);
    onBand(key);
  };
  const keyPress = (key: string) => (event: ReactKeyboardEvent) => {
    if (event.key !== 'Enter' && event.key !== ' ') return;
    event.preventDefault();
    event.stopPropagation();
    onBand(key);
  };
  return (
    <svg className="drawing-net" width={width} height={height} viewBox={`${ox} ${oy} ${width} ${height}`} aria-hidden={false}>
      {layout.lines.map((l) => {
        const faded = lit != null && !l.dots.some((d) => d.bandKey === bandKey);
        const { colour, hollow } = lineStroke(l, coloured);
        return (
          <g key={l.key} className={faded ? 'drawing-net__line drawing-net--faded' : 'drawing-net__line'} data-testid="net-line" data-owner={l.ownerId}>
            <line x1={l.x} y1={l.y0} x2={l.x} y2={l.y1} stroke={colour} strokeWidth={hollow ? TRUNK_MIN_W : 1.4} />
            {hollow && <line x1={l.x} y1={l.y0} x2={l.x} y2={l.y1} stroke="var(--page)" strokeWidth={TRUNK_MIN_W * 0.4} />}
            {l.dots.map((d) => (
              <circle key={d.bandKey} cx={l.x} cy={d.y} r={3.5} fill={colour} data-testid="net-dot" />
            ))}
          </g>
        );
      })}
      {layout.bands.map((b) => {
        const on = b.key === bandKey;
        const faded = bandKey != null && !on;
        const colour = coloured != null ? bandColour(b, coloured) : 'var(--ink)';
        const cls = ['drawing-net__band', `drawing-net__band--${b.kind}`, on && 'drawing-net__band--on', faded && 'drawing-net--faded'].filter(Boolean).join(' ');
        const [x0, x1, y0, y1] = [b.x0 - LABEL_GUTTER, b.x1 + 4, b.y - TITLE_UP, b.y + TITLE_UP];
        return (
          <g
            key={b.key}
            className={cls}
            role="button"
            tabIndex={0}
            aria-pressed={on}
            aria-label={`${b.title}${b.detail != null ? `, ${b.detail}` : ''}: show its members and open its page`}
            data-testid="net-band"
            data-band={b.key}
            onClick={press(b.key)}
            onKeyDown={keyPress(b.key)}
          >
            <rect x={x0} y={y0} width={x1 - x0} height={y1 - y0} fill="transparent" />
            {b.kind === 'vpn' ? (
              <>
                <line x1={b.x0} y1={b.y - 1.5} x2={b.x1} y2={b.y - 1.5} stroke={colour} strokeWidth={1} />
                <line x1={b.x0} y1={b.y + 1.5} x2={b.x1} y2={b.y + 1.5} stroke={colour} strokeWidth={1} />
              </>
            ) : (
              <line x1={b.x0} y1={b.y} x2={b.x1} y2={b.y} stroke={colour} strokeWidth={b.kind === 'docker' ? 1.4 : 2.4} />
            )}
            <text x={b.x0 - 10} y={b.y} textAnchor="end" dominantBaseline="middle" className="drawing-net__title">
              {b.title}
              {b.detail != null && <tspan className="drawing-net__detail"> {b.detail}</tspan>}
            </text>
            {on && (
              <path
                className="drawing-net__ticks"
                d={[
                  `M${x0} ${y0 + TICK}V${y0}H${x0 + TICK}`,
                  `M${x1 - TICK} ${y0}H${x1}V${y0 + TICK}`,
                  `M${x0} ${y1 - TICK}V${y1}H${x0 + TICK}`,
                  `M${x1 - TICK} ${y1}H${x1}V${y1 - TICK}`,
                ].join('')}
                fill="none"
                stroke="var(--ink)"
                strokeWidth={2}
                data-testid="net-band-ticks"
              />
            )}
          </g>
        );
      })}
    </svg>
  );
}

function ContainerNode({ data }: NodeProps<Node<ContainerData, 'netContainer'>>) {
  return (
    <div className="drawing-net-container">
      <span className="drawing-net-container__name">{data.name}</span>
      {data.detail !== '' && <span className="drawing-net-container__detail">{data.detail}</span>}
    </div>
  );
}

/** On a phone the gutter of band titles is off the screen's left edge more often than not, so each band's title
 * is pinned to that edge at the band's height instead, and pans up and down with it (Key Maker, 12 Dec 2026). */
function PinnedBandTitles({ bands, bandKey, onBand }: { bands: readonly NetBand[]; bandKey: string | null; onBand: (key: string | null) => void }) {
  const { y, zoom } = useViewport();
  return (
    <div className="drawing-net__pinned" data-testid="net-pinned-titles">
      {bands.map((b) => (
        <button
          key={b.key}
          type="button"
          className={b.key === bandKey ? 'drawing-net__pin drawing-net__pin--on' : bandKey != null ? 'drawing-net__pin drawing-net--faded' : 'drawing-net__pin'}
          style={{ top: b.y * zoom + y }}
          aria-pressed={b.key === bandKey}
          data-band={b.key}
          onClick={(event) => {
            ownPress(event);
            onBand(b.key);
          }}
        >
          {b.title}
          {b.detail != null && <span className="drawing-net__pin-detail"> {b.detail}</span>}
        </button>
      ))}
    </div>
  );
}

const nodeTypes = { diagramBox: DiagramBoxNode, netInk: InkNode, netContainer: ContainerNode };
const INK_PAD = 40;

function NetworkInner({ doc, view, derived, overlays, spots, selected, onSelect, bandKey, onBand, onPlace, hostnameOf, zoom, onZoomChange, fitRequest, cameraHub, minimap, links, routing }: NetworkDrawingProps) {
  const phone = usePhone();
  const { rf, band, wheel, setWheel, handleMove, handleMoveEnd } = useDiagramCamera({ zoom, onZoomChange, fitRequest, cameraHub, selected, onSelect });
  const rootRef = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState<{ id: string; x: number; y: number } | null>(null);
  const diagramBoxes = useMemo(() => layoutDiagram(view), [view]);
  const layout = useMemo(() => layoutNetworks({ doc, diagramBoxes, derived, overlays, spots, dragging, hostnameOf }), [doc, diagramBoxes, derived, overlays, spots, dragging, hostnameOf]);
  const slots = useMemo(() => new Map((links?.key ?? []).map((r) => [r.vlanId, r.slot])), [links]);
  const openOverlay = bandKey?.startsWith('vpn:') ? (overlays.find((o) => `vpn:${o.id}` === bandKey) ?? null) : null;
  const selectedId = selected?.kind === 'chassis' ? selected.id : null;

  const ink = useMemo((): Node<InkData, 'netInk'> => {
    const xs = [...layout.bands.flatMap((b) => [b.x0 - LABEL_GUTTER, b.x1]), ...layout.boxes.flatMap((b) => [b.x, b.x + b.w]), ...layout.containers.flatMap((c) => [c.x, c.x + c.w])];
    const ys = [...layout.bands.map((b) => b.y - TITLE_UP), ...layout.boxes.flatMap((b) => [b.y, b.y + b.h]), ...layout.containers.flatMap((c) => [c.y, c.y + c.h])];
    const [ox, oy] = [Math.min(0, ...xs) - INK_PAD, Math.min(0, ...ys) - INK_PAD];
    const [w, h] = [Math.max(0, ...xs) + INK_PAD - ox, Math.max(0, ...ys) + INK_PAD - oy];
    return { id: 'net-ink', type: 'netInk', position: { x: ox, y: oy }, width: w, height: h, zIndex: -1, draggable: false, selectable: false, focusable: false, className: 'drawing-net-ink', data: { layout, ox, oy, bandKey, slots, onBand } };
  }, [layout, bandKey, slots, onBand]);

  const lit = useMemo(() => (bandKey != null ? (layout.members.get(bandKey) ?? new Set<string>()) : null), [bandKey, layout]);
  const shown: Node[] = useMemo(
    () => [
      ...layout.boxes.map((b) => ({
        id: b.id,
        type: 'diagramBox',
        position: { x: b.x, y: b.y },
        width: b.w,
        height: b.h,
        draggable: onPlace != null,
        ariaLabel: looseDeviceSays(b.hostname, b.role, b.rackLabel ?? ''),
        domAttributes: SAID_AS.device,
        className: lit != null && !lit.has(b.id) ? 'trace-faded' : undefined,
        data: { deviceId: b.id, hostname: b.hostname, selected: b.id === selectedId, words: [], icon: null, lens: routing?.devices.get(b.id) ?? [], stopped: false, strip: null } satisfies BoxData,
      })),
      ...layout.containers.map((c) => ({
        id: `container:${c.id}`,
        type: 'netContainer',
        position: { x: c.x, y: c.y },
        width: c.w,
        height: c.h,
        draggable: false,
        selectable: false,
        className: lit != null && !lit.has(c.id) ? 'trace-faded' : undefined,
        data: { name: c.name, detail: c.detail } satisfies ContainerData,
      })),
    ],
    [layout, onPlace, lit, selectedId, routing],
  );
  const powered = usePowerFade(shown, []);
  const nodes = useMemo(() => [ink, ...powered.nodes], [ink, powered.nodes]);

  // What React Flow loses before its drag threshold is added back, as on the Canvas (`dragLost.ts`).
  const pressAt = useRef<{ x: number; y: number } | null>(null);
  const lost = useRef({ x: 0, y: 0 });
  const handleDragStart: OnNodeDrag = useCallback(
    (event) => {
      lost.current = dragLost(pressAt.current, pointerAt(event), rf.getZoom());
    },
    [rf],
  );
  const handleDrag: OnNodeDrag = useCallback((_e, node) => {
    if (node.type !== 'diagramBox') return;
    setDragging({ id: node.id, x: node.position.x + lost.current.x, y: node.position.y + lost.current.y });
  }, []);
  // The arrival fit stops at the least zoom on a narrow screen and centres there, which can leave the first band
  // under the tool row (a phone). Then the drawing moves down to start just below the row. After the fit has
  // landed: a frame is too soon for it.
  useEffect(() => {
    const frame = window.setTimeout(() => {
      const row = canvasToolRow()?.getBoundingClientRect();
      const pane = rootRef.current?.getBoundingClientRect();
      const first = layout.bands[0];
      if (row == null || row.height === 0 || pane == null || first == null) return;
      const vp = rf.getViewport();
      // The first band's line, with room above it for its title (pinned on a phone, in the gutter elsewhere).
      const top = pane.top + vp.y + first.y * vp.zoom;
      const below = row.bottom + 32;
      if (top < below) void rf.setViewport({ ...vp, y: vp.y + below - top });
    }, 250);
    return () => window.clearTimeout(frame);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once on arrival, after the fit
  }, []);
  const handleDragStop: OnNodeDrag = useCallback(
    (_e, node) => {
      setDragging(null);
      if (node.type !== 'diagramBox' || onPlace == null) return;
      onPlace([{ id: node.id, x: node.position.x + lost.current.x, y: node.position.y + lost.current.y }]);
    },
    [onPlace],
  );

  return (
    <div
      ref={rootRef}
      className="drawing drawing--diagram drawing--by-network"
      data-look="diagram"
      data-arrangement="by_network"
      data-zoom-band={band}
      onPointerDownCapture={(event) => {
        pressAt.current = { x: event.clientX, y: event.clientY };
      }}
      onKeyDown={(event) => {
        const on = enterOn(event.nativeEvent);
        if (on != null && on.kind === 'node' && !on.id.startsWith('container:') && on.id !== 'net-ink') onSelect({ kind: 'chassis', id: on.id });
      }}
    >
      <ReactFlow
        nodes={nodes}
        edges={[]}
        nodeTypes={nodeTypes}
        ariaLabelConfig={KEYS_SAID}
        nodesConnectable={false}
        nodesDraggable={onPlace != null}
        elementsSelectable={false}
        onNodeClick={(_e, node) => {
          if (node.type !== 'diagramBox') return;
          onBand(null);
          onSelect({ kind: 'chassis', id: node.id });
        }}
        onNodeDragStart={handleDragStart}
        onNodeDrag={handleDrag}
        onNodeDragStop={handleDragStop}
        onPaneClick={() => {
          onBand(null);
          onSelect(null);
        }}
        onMove={handleMove}
        onMoveEnd={handleMoveEnd}
        minZoom={MIN_ZOOM}
        maxZoom={DIAGRAM_MAX_ZOOM}
        panOnScroll={wheel === 'scroll'}
        zoomOnScroll={wheel === 'zoom'}
        deleteKeyCode={null}
        proOptions={{ hideAttribution: true }}
      >
        <Background gap={U_PX} size={1} />
        <CanvasMiniMap enabled={minimap === true} />
        {phone && <PinnedBandTitles bands={layout.bands} bandKey={bandKey} onBand={onBand} />}
      </ReactFlow>
      {openOverlay != null && <OverlayCard overlay={openOverlay} onClose={() => onBand(null)} />}
      {layout.bands.length === 0 ? (
        <div className="drawing-lens-key" data-testid="by-network-empty">
          <span>No networks in this design yet. A VLAN, subnet, Docker network or VPN added in Inventory › Networks draws here as a band.</span>
        </div>
      ) : (
        <div className="drawing-lens-key drawing-net__key" data-testid="by-network-key">
          <span>One line per interface · a dot where it joins</span>
        </div>
      )}
      <CanvasTools wheel={wheel} onWheel={setWheel} />
      <CollabLayer />
    </div>
  );
}

export function NetworkDrawing(props: NetworkDrawingProps) {
  return (
    <ReactFlowProvider>
      <NetworkInner {...props} />
    </ReactFlowProvider>
  );
}
