import { useMemo, useState, type CSSProperties, type MouseEvent } from 'react';
import { Handle, Position, type Node, type NodeProps } from '@xyflow/react';

import '../../styles/shelf.css';

import { PORT_GLYPHS } from '../ports';
// `ShelfView`/`OccupantView` are new shapes (ADR-0051
// §1) — read straight off `document/view.ts` for the same reason
// `elevation.ts`'s own file header gives: `./contract.ts` (off limits this
// session) has not widened its re-export list to carry them yet.
import type { OccupantView, ShelfView } from '../../document/view';
import type { PortView, Sheath } from './contract';
import type { LiveDrag } from './ChassisNode';
import { shelfOccupantFaceplateItems, type Facing } from './elevation';
import { RACK_INNER_PX, U_PX, glyphScaleBudgetCap } from './geometry';
import { useLive } from './liveStore';
import { LitPathMark } from './CableOverlayEdge';
import { portKindFor } from './portGlyph';
import { portSays } from './faceplate';
import { isLoosePort, portHandleFlags } from './missingLinks';
import { ownPress } from './ownPress';
import { PortPick } from './PortPick';
import { SHEATH_VAR } from './sheath';
import { ShelfGrips, type ResizeShelf } from './ShelfGrips';

/** Static, per element — CSS reads the live zoom half itself. */
const OCCUPANT_LABEL_BASE_PX = 9;
/** Computed once, since both inputs are constants — read by every occupant box's own `--budget-cap`. */
const OCCUPANT_GLYPH_BUDGET_CAP = glyphScaleBudgetCap(Math.max(0, U_PX - OCCUPANT_LABEL_BASE_PX));

/** See the file header on `elevation.ts`'s own `shelfOccupantFaceplateItem`:
 * `OccupantView` (`contract.ts`) carries no catalogue "role"
 * finer than `kind: 'chassis' | 'passive'` — nothing that names a switch a
 * switch. UI-SPEC "Ports": "Patch-facing gear (switches, panels) shows
 * ports always; everything else reveals on hover or selection." A passive
 * occupant (an outlet block, a stub panel sitting on the shelf) is
 * patch-facing by definition — it has no other job. A `chassis` occupant is
 * read as patch-facing when it carries more than two ports, the plainest
 * line the Shelf board's own three occupants draw: `sw-desk-01`'s eight
 * ports (patch-facing, shown) against `nuc-01`'s two and `ont-01`'s few
 * (both closed at the rack stop). Named here, not asserted as fact, for the
 * lead to confirm or correct — the same caveat `paths.ts`'s own `isPanel`
 * carries for an inferred rule with nothing in the schema to read it off.
 */
function isPatchFacing(occupant: Pick<OccupantView, 'kind' | 'ports'>): boolean {
  return occupant.kind === 'passive' || occupant.ports.length > 2;
}

export interface ShelfPlateNodeData extends Record<string, unknown> {
  shelf: ShelfView;
  elevation: Facing;
  /** `design/places/renders/Shelf.png`: an occupied shelf's own render shows
   * a box per occupant with no gap between them. Neither `ShelfView` nor
   * `api/catalogue.ts` carries a shelf's own slot capacity yet (this
   * session's CONTRACT does not add one) — `null` until a caller can supply
   * one, which draws occupants only, no gap invented for a capacity nobody
   * stated. */
  slotCount: number | null;
  /** Present when the shelf can be resized by its grips (a writer). */
  rackId?: string;
  onResize?: ResizeShelf;
  onSelectShelf: () => void;
  /** Steps into the shelf's own view. Absent: "+N" only selects the shelf. */
  onOpenShelf?: () => void;
  onSelectOccupant: (occupantId: string) => void;
  onSelectPort: (portId: string) => void;
  portSheath: ReadonlyMap<string, Sheath>;
}

export type ShelfPlateNodeType = Node<ShelfPlateNodeData, 'shelf'>;

/** This shelf's own occupant ids, and every cable id ending on one of their
 * ports — what `useShelfLiveData` scopes its selectors against. */
function useMyIds(shelf: ShelfView): { occupantIds: ReadonlySet<string>; myCableIds: ReadonlySet<string> } {
  return useMemo(() => {
    const occupantIds = new Set<string>();
    const myCableIds = new Set<string>();
    for (const occupant of shelf.occupants) {
      occupantIds.add(occupant.id);
      for (const p of occupant.ports) if (p.cable) myCableIds.add(p.cable.cableId);
    }
    return { occupantIds, myCableIds };
  }, [shelf]);
}

/** Each selector answers for this shelf alone, so a change elsewhere never
 * rebuilds this shelf's own node. `selectedOccupantId` is `selected` read as "one of this shelf's own occupants," or `null`. */
function useShelfLiveData(shelfId: string, occupantIds: ReadonlySet<string>, myCableIds: ReadonlySet<string>) {
  const selected = useLive((s) => s.selected?.kind === 'shelf' && s.selected.id === shelfId);
  const selectedOccupantId = useLive((s) =>
    s.selected?.kind === 'occupant' && occupantIds.has(s.selected.id) ? s.selected.id : null,
  );
  const litCableId = useLive((s) => (s.litCableId != null && myCableIds.has(s.litCableId) ? s.litCableId : null));
  const dragFromPortId = useLive((s) => s.dragFromPortId);
  const livePortIds = useLive((s) => s.livePortIds);
  const cameraStop = useLive((s) => s.cameraStop);
  const liveDrag: LiveDrag = dragFromPortId != null ? { fromPortId: dragFromPortId, livePortIds } : null;
  return { selected, selectedOccupantId, litCableId, liveDrag, cameraStop };
}

/** A press on a thing on the shelf is the thing's, not the shelf's. A device's is passed on to the quick card,
 * which answers for it as for a device in a rack (`ownPress.ts`). A passive thing (a splitter, an outlet) has no
 * card of its own yet, and the shelf's would speak for the wrong thing. */
function pressThing(event: MouseEvent, occupant: Pick<OccupantView, 'kind'>): void {
  if (occupant.kind === 'chassis') ownPress(event);
  else event.stopPropagation();
}

interface GlyphRowProps {
  ports: PortView[];
  /** `--budgeted` for the compact rack-stop box (capped to its own row
   * budget), `--zoomed` for the faceplate inset (uncapped, true counter-scale). */
  glyphClassName: string;
  showLabels: boolean;
  onSelectPort: (portId: string) => void;
  liveDrag: LiveDrag;
  portSheath: ShelfPlateNodeData['portSheath'];
  litCableId: string | null;
}

/** One occupant's ports for the compact box and the faceplate inset; each
 * glyph carries a `Handle` under its port id, as a chassis port does. */
function GlyphRow({ ports, glyphClassName, showLabels, onSelectPort, liveDrag, portSheath, litCableId }: GlyphRowProps) {
  return (
    <div className="drawing-shelf__glyph-row">
      {ports.map((port) => {
        const kind = portKindFor(port.connector);
        if (kind == null) return null;
        const Glyph = PORT_GLYPHS[kind];
        const cable = port.cable ?? null;
        const cabled = cable != null;
        const sheath = cabled ? portSheath.get(port.id) : undefined;

        const isOrigin = liveDrag?.fromPortId === port.id;
        const isLive = isOrigin || (liveDrag != null && liveDrag.livePortIds.has(port.id));
        const dimmedByDrag = liveDrag != null && !isLive;
        const dimmedByLitPath = litCableId != null && cable?.cableId !== litCableId;
        const dimmed = dimmedByDrag || dimmedByLitPath;

        const style: Record<string, string | number> = {};
        if (dimmed) style.opacity = 'var(--phantom)';
        if (sheath != null) style['--port-sheath'] = SHEATH_VAR[sheath];
        // Its name and its tip, in a rack port's words (`ChassisNode.tsx`).
        const says = portSays(port, null, null);

        return (
          <button
            key={port.id}
            type="button"
            data-port-id={port.id}
            title={says}
            className={
              cabled
                ? 'drawing-shelf__port drawing-shelf__port--cabled nodrag'
                : 'drawing-shelf__port nodrag'
            }
            style={style}
            onClick={(event: MouseEvent) => {
              // The port's own press, not its box's; the port's card still comes (`ownPress.ts`).
              ownPress(event);
              onSelectPort(port.id);
            }}
          >
            <Glyph cabled={cabled} title={says} className={glyphClassName} />
            {showLabels && (
              <span className="drawing-shelf__port-label">
                {port.label} · {port.connector}
              </span>
            )}
            <Handle
              type="source"
              position={Position.Right}
              id={port.id}
              {...portHandleFlags(cabled, isLoosePort(port))}
              className="drawing-shelf__port-handle"
            />
            <PortPick portId={port.id} />
          </button>
        );
      })}
    </div>
  );
}

/** One occupant box at the rack stop — `design/places/renders/Shelf.png`'s
 * own left panel: named boxes left to right by slot, each showing its model
 * or a dotted TYPED mark on a sketch. */
function OccupantBox({
  occupant,
  ports,
  open,
  selected,
  onSelectOccupant,
  onSelectPort,
  liveDrag,
  portSheath,
  litCableId,
}: {
  occupant: OccupantView;
  ports: PortView[];
  open: boolean;
  selected: boolean;
  onSelectOccupant: () => void;
  onSelectPort: (portId: string) => void;
  liveDrag: LiveDrag;
  portSheath: ShelfPlateNodeData['portSheath'];
  litCableId: string | null;
}) {
  const patchFacing = isPatchFacing(occupant);
  // `design/places/renders/Shelf.png`: patch-facing gear shows its ports at
  // the rack stop; everything else shows ports only once opened (the inset
  // below) — UI-SPEC "Ports"' own "Patch-facing gear... shows ports always;
  // everything else reveals on hover or selection," applied to a shelf
  // occupant.
  const showCompactPorts = patchFacing && !open;
  const style = { '--budget-cap': OCCUPANT_GLYPH_BUDGET_CAP } as CSSProperties;

  return (
    <button
      type="button"
      className={
        selected
          ? 'drawing-shelf__occupant drawing-shelf__occupant--selected nodrag'
          : 'drawing-shelf__occupant nodrag'
      }
      style={style}
      data-device-chassis={occupant.kind === 'chassis' ? occupant.id : undefined}
      onClick={(event: MouseEvent) => {
        pressThing(event, occupant);
        onSelectOccupant();
      }}
    >
      <span className="drawing-shelf__occupant-header">
        <span className="drawing-shelf__occupant-label">{occupant.label}</span>
        {occupant.sketch && (
          // `design/places/renders/Shelf.png`: a dotted TYPED mark on a
          // sketch — a fact about provenance, not risk, so it carries no
          // colour
          // (UI-SPEC "Look": colour is reserved to error/warning/
          // recommendation/confirmation) — a dotted hairline only, the same
          // device `.drawing-chassis__inlet--unfitted` already uses for "a
          // state with nothing to colour."
          <span className="drawing-shelf__typed" aria-label="typed by hand">
            typed
          </span>
        )}
      </span>
      {!occupant.sketch && occupant.model && <span className="drawing-shelf__occupant-model">{occupant.model}</span>}
      {showCompactPorts && (
        <GlyphRow
          ports={ports}
          glyphClassName="drawing-port-glyph--budgeted"
          showLabels={false}
          onSelectPort={onSelectPort}
          liveDrag={liveDrag}
          portSheath={portSheath}
          litCableId={litCableId}
        />
      )}
    </button>
  );
}

/** The faceplate-stop inset — `design/places/renders/Shelf.png`'s own
 * middle panel: at the faceplate stop an occupant opens beside the shelf,
 * its ports at full glyph size with labels. Positioned outside the plate's
 * own box (`shelf.css`'s `.drawing-shelf__inset`, `left: 100%`) so it reads
 * as something opening beside the row rather than inside it, exactly that
 * board's own middle panel. It is ordinary flow-space content, a plain
 * child of this same React Flow node — Motion #10's "the same camera as
 * everything else" is then simply true, with nothing extra to build for it:
 * there is no second, independently-scaling layer here. */
function OccupantInset({
  occupant,
  ports,
  onSelectPort,
  liveDrag,
  portSheath,
  litCableId,
}: {
  occupant: OccupantView;
  ports: PortView[];
  onSelectPort: (portId: string) => void;
  liveDrag: LiveDrag;
  portSheath: ShelfPlateNodeData['portSheath'];
  litCableId: string | null;
}) {
  return (
    <div className={occupant.sketch ? 'drawing-shelf__inset drawing-shelf__inset--sketch' : 'drawing-shelf__inset'}>
      <div className="drawing-shelf__inset-header">
        <span className="drawing-shelf__inset-label">{occupant.label}</span>
        {occupant.model ? (
          <span className="drawing-shelf__inset-model">{occupant.model}</span>
        ) : (
          <span className="drawing-shelf__typed" aria-label="typed by hand">
            no catalogue entry — typed
          </span>
        )}
      </div>
      <GlyphRow
        ports={ports}
        glyphClassName="drawing-port-glyph--zoomed"
        showLabels
        onSelectPort={onSelectPort}
        liveDrag={liveDrag}
        portSheath={portSheath}
        litCableId={litCableId}
      />
    </div>
  );
}

/** The shelf — `design/places/renders/Shelf.png`: a shelf draws in the rack
 * at its units as a plate labelled with the shelf's label and "SHELF
 * <height>U", its occupants as named boxes left to right by slot. A sibling
 * React Flow node aligned to the rack's own frame exactly as `ChassisNode.tsx` is
 * (`RackNode.tsx`'s own file header: "Chassis are not drawn here... sibling
 * React Flow nodes positioned to align with this rack's frame") — this
 * session's own wiring note is that a caller lays
 * this node out the same way, from `ShelfView.positionU`/`.heightU`, never
 * from `RackView.chassis` (a shelf is never in that list, per
 * `contract.ts`). */

/**
 * `design/places/renders/Shelf.png`'s own 2U example gives the plate a
 * header row (the shelf's label and its "SHELF <height>U" tag) above an
 * occupants row — two rows, stacked, the way `ChassisNode.tsx`'s own 1U box
 * stacks a header above a port row. A 1U shelf has only `U_PX` (16
 * flow-space px) total to give both, the same budget a 1U chassis's header
 * and port row already have to share (`ChassisNode.tsx`'s own
 * `HEADER_MIN_PX`/`portsBudgetPx` split) — not enough room left over for a
 * full occupant box's own label-plus-model-plus-ports stack once a header
 * row has taken its share. `'compact'` is the one-row answer this session
 * settled on for exactly that height: the shelf's own name at the left, its
 * occupants as small named boxes to the right, in the SAME row — no "SHELF
 * <height>U" tag, since a 1U row has no room for it. Anything taller draws
 * `'full'`, the two-row layout the board itself shows. */
export function shelfPlateMode(heightU: number): 'compact' | 'full' {
  return heightU <= 1 ? 'compact' : 'full';
}

/** A 1U shelf's row is one rack wide (`RACK_INNER_PX`), at `--t-micro`. Names are
 * drawn whole, never cut to "padpar…": as many as fit, then one "+N" chip for the
 * rest, which opens the shelf. Widths are estimated from the character count,
 * the way `faceplate.ts` sizes a name, since every size here is fixed flow px. */
const COMPACT_CHAR_PX = 5.1;
const COMPACT_CHIP_PAD_PX = 9;
const COMPACT_GAP_PX = 3;
const COMPACT_LABEL_MAX_PX = 72;
const COMPACT_MORE_PX = 26;

export function compactChipPx(name: string): number {
  return Math.ceil(name.length * COMPACT_CHAR_PX) + COMPACT_CHIP_PAD_PX;
}

/** How many of `names`, left to right, draw whole beside the shelf's own label; the
 * rest fold into "+N". */
export function fitCompactOccupants(shelfLabel: string, names: readonly string[]): number {
  const labelPx = Math.min(COMPACT_LABEL_MAX_PX, Math.ceil(shelfLabel.length * COMPACT_CHAR_PX));
  const room = RACK_INNER_PX - 8 - labelPx - COMPACT_GAP_PX;
  let used = 0;
  for (let i = 0; i < names.length; i += 1) {
    const next = used + compactChipPx(names[i]!) + (i > 0 ? COMPACT_GAP_PX : 0);
    const reserve = i < names.length - 1 ? COMPACT_GAP_PX + COMPACT_MORE_PX : 0;
    if (next + reserve > room) return i;
    used = next;
  }
  return names.length;
}

/** One handle per port, each covering the whole name chip it sits in: the cable reads the chip's box
 * off it (`surfacePortBox`, `CableEdge.tsx`) and leaves from the chip's bottom or top edge, toward its
 * other end. Bottom is only React Flow's own point, for a line drawn without that box. */
function compactHandles(ports: readonly PortView[]) {
  return ports.map((port) => (
    <Handle
      key={port.id}
      type="source"
      position={Position.Bottom}
      id={port.id}
      isConnectable={port.cable == null}
      className="drawing-shelf__compact-port-handle"
    />
  ));
}

export function ShelfPlate({ data }: NodeProps<ShelfPlateNodeType>) {
  const { shelf, elevation, slotCount, rackId, onResize, onSelectShelf, onOpenShelf, onSelectOccupant, onSelectPort, portSheath } = data;
  const { occupantIds, myCableIds } = useMyIds(shelf);
  const { selected, selectedOccupantId, litCableId, liveDrag, cameraStop } = useShelfLiveData(shelf.id, occupantIds, myCableIds);
  const height = shelf.heightU * U_PX;
  const [slotPreview, setSlotPreview] = useState<number | null>(null);

  const items = shelfOccupantFaceplateItems(shelf, elevation);
  const bySlot = new Map(items.map((item) => [item.occupant.slot, item]));
  // `design/places/renders/Shelf.png`: from the shelf's slot count if the
  // catalogue gives one, else occupants only — see
  // `ShelfPlateNodeData.slotCount`'s own doc.
  const slotNumbers: number[] =
    (slotPreview ?? slotCount) != null && (slotPreview ?? slotCount)! > 0
      ? Array.from({ length: (slotPreview ?? slotCount)! }, (_, i) => i + 1)
      : items.map((i) => i.occupant.slot);

  const openOccupant =
    cameraStop === 'faceplate' && selectedOccupantId != null
      ? items.find((i) => i.occupant.id === selectedOccupantId)
      : undefined;

  // `mode` is read off the shelf's own height alone, the same at every
  // camera stop — a 1U shelf's `height` below stays fixed at one `U_PX`
  // (16 flow px) regardless of zoom, and `.drawing-shelf__header`'s own
  // `min-height` (`shelf.css`) already claims most of that box, so forcing
  // `'full'` at the faceplate stop left `.drawing-shelf__occupants`
  // clipped to nothing rather than legible — a 1U shelf never got the room
  // `ChassisNode.tsx`'s own 1U box has via its glyph-scale budget, since
  // `OccupantBox` does not shrink to fit the way a port row does. Compact
  // mode's own occupant chips stay readable at any height, and the
  // faceplate-stop inset below opens beside them exactly as it would beside
  // the full layout's occupant boxes.
  const mode = shelfPlateMode(shelf.heightU);

  const grips =
    selected && onResize && rackId !== undefined ? (
      <ShelfGrips
        shelf={shelf}
        rackId={rackId}
        slotsNow={slotCount ?? Math.max(1, ...items.map((i) => i.occupant.slot))}
        onResize={onResize}
        onSlotsPreview={setSlotPreview}
      />
    ) : null;

  const bundleHandle = (
    // A bundle band's one shared anchor per shelf, the same trick
    // `ChassisNode.tsx`'s own `__bundle__` handle uses, so a bundled cable
    // can still anchor to "the shelf" as a whole at the closet stop even
    // before a per-occupant handle is resolvable.
    <>
      <Handle type="source" position={Position.Left} id="__bundle__" className="drawing-shelf__bundle-handle nodrag" />
      <LitPathMark cableIds={myCableIds} />
    </>
  );

  if (mode === 'compact') {
    const fit = fitCompactOccupants(shelf.label, items.map((i) => i.occupant.label));
    const shown = items.slice(0, fit);
    const folded = items.slice(fit);
    return (
      <div
        className={
          // `nopan`: React Flow's double-click zoom otherwise swallows the double-click that steps into the shelf.
          selected ? 'drawing-shelf drawing-shelf--compact drawing-shelf--selected nopan' : 'drawing-shelf drawing-shelf--compact nopan'
        }
        style={{ height }}
        onClick={(event: MouseEvent) => {
          ownPress(event);
          onSelectShelf();
        }}
      >
        <div className="drawing-shelf__compact-row">
          <span className="drawing-shelf__label" title={shelf.label}>{shelf.label}</span>
          {/* Gap 4: never an empty plate — the shelf's own name above is
              always drawn, occupants or not; this row is simply empty when
              there are none. */}
          <div className="drawing-shelf__compact-occupants">
            {shown.map((item) => (
              <button
                key={item.occupant.id}
                type="button"
                title={item.occupant.label}
                data-device-chassis={item.occupant.kind === 'chassis' ? item.occupant.id : undefined}
                className={
                  selectedOccupantId === item.occupant.id
                    ? 'drawing-shelf__compact-occupant drawing-shelf__compact-occupant--selected nodrag'
                    : 'drawing-shelf__compact-occupant nodrag'
                }
                onClick={(event: MouseEvent) => {
                  pressThing(event, item.occupant);
                  onSelectOccupant(item.occupant.id);
                }}
              >
                {item.occupant.label}
                {compactHandles(item.ports)}
              </button>
            ))}
            {folded.length > 0 && (
              // The rest of the shelf, counted. A click steps into the shelf, which draws every one;
              // their ports keep an anchor here so a cable to them still draws.
              <button
                type="button"
                title={folded.map((item) => item.occupant.label).join(', ')}
                aria-label={onOpenShelf ? `Open shelf: ${folded.length} more` : undefined}
                className="drawing-shelf__compact-more nodrag"
                onClick={(event: MouseEvent) => {
                  if (onOpenShelf) {
                    event.stopPropagation();
                    onOpenShelf();
                    return;
                  }
                  ownPress(event);
                  onSelectShelf();
                }}
              >
                +{folded.length}
                {folded.map((item) => compactHandles(item.ports))}
              </button>
            )}
          </div>
        </div>
        {openOccupant && (
          <OccupantInset
            occupant={openOccupant.occupant}
            ports={openOccupant.ports}
            onSelectPort={onSelectPort}
            liveDrag={liveDrag}
            portSheath={portSheath}
            litCableId={litCableId}
          />
        )}
        {bundleHandle}
        {grips}
      </div>
    );
  }

  return (
    <div
      className={selected ? 'drawing-shelf drawing-shelf--selected nopan' : 'drawing-shelf nopan'}
      style={{ height }}
      onClick={(event: MouseEvent) => {
        ownPress(event);
        onSelectShelf();
      }}
    >
      <div className="drawing-shelf__header">
        <span className="drawing-shelf__label">{shelf.label}</span>
        <span className="drawing-shelf__height">SHELF {shelf.heightU}U</span>
      </div>
      <div className="drawing-shelf__occupants">
        {slotNumbers.length === 0 && <div className="drawing-shelf__empty">Nothing on this shelf</div>}
        {slotNumbers.map((slot) => {
          const item = bySlot.get(slot);
          if (!item) {
            // `design/places/renders/Shelf.png`: empty slots draw as
            // hatched gaps the way free units do — `.drawing-rack__free`'s
            // own hatch, `shelf.css`'s `.drawing-shelf__gap` shares its
            // token.
            return <div key={`gap-${slot}`} className="drawing-shelf__gap" aria-hidden="true" />;
          }
          return (
            <OccupantBox
              key={item.occupant.id}
              occupant={item.occupant}
              ports={item.ports}
              open={openOccupant?.occupant.id === item.occupant.id}
              selected={selectedOccupantId === item.occupant.id}
              onSelectOccupant={() => onSelectOccupant(item.occupant.id)}
              onSelectPort={onSelectPort}
              liveDrag={liveDrag}
              portSheath={portSheath}
              litCableId={litCableId}
            />
          );
        })}
      </div>
      {openOccupant && (
        <OccupantInset
          occupant={openOccupant.occupant}
          ports={openOccupant.ports}
          onSelectPort={onSelectPort}
          liveDrag={liveDrag}
          portSheath={portSheath}
          litCableId={litCableId}
        />
      )}
      {bundleHandle}
      {grips}
    </div>
  );
}
