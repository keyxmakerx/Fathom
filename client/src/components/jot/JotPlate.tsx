// The plate drawn large, shared by jot mode (ADR-0060 decision 10) and the bench (ADR-0102): its name to
// move it by, its ports to start a lead from, and on a hand-typed box the port drop and arranging.
import { useState, type JSX, type PointerEvent as ReactPointerEvent, type ReactNode } from 'react';

import { PORT_FACE_VALUES, faceWords } from '../../document/compat';
import type { PortView } from '../../document/view';
import { GLYPH_SIZE, PORT_GLYPHS } from '../ports';
import { connectorName, type PortBox } from '../drawing/faceplate';
import { faceCaptions, type JotPlate } from './jotLayout';
import type { SnappedPort } from './portArrange';

/** A port kind dragged from jot mode's Add port tray. */
export const PORT_DRAG_MIME = 'application/x-fathom-port-kind';

/** A port being dragged on its plate: where it would settle now, and the guides it lines up on. */
export interface PortDrag extends SnappedPort {
  plateId: string;
  portId: string;
  /** Where the pointer has the port's centre now, kept on the plate; it snaps to `cx`/`cy` on drop. */
  px: number;
  py: number;
}

/** A port moves only on a hand-typed box, and only if it is not a catalogue port. */
function movable(plate: JotPlate, portId: string): boolean {
  if (plate.chassis.model !== '') return false;
  const port = plate.ports.find((p) => p.id === portId);
  // A place is thousandths of the port's own face (ADR-0101) and this plate is the front: a port on
  // another face is arranged in Draw faces.
  return port !== undefined && port.rowKind === undefined && port.face === 'front';
}


/** One plate drawn large: jot mode's device and boxes, and every plate on the bench. Ports start a lead on
 * press; on a hand-typed box they take dropped port kinds and, while arranging, move. */
export function Plate(props: {
  plate: JotPlate;
  selected: boolean;
  lit: string | null;
  canDraw: boolean;
  onStartMove: (e: ReactPointerEvent, p: JotPlate) => void;
  onStartWire: (e: ReactPointerEvent, p: JotPlate, portId: string) => void;
  onMoveWire: (e: ReactPointerEvent) => void;
  onEndWire: (e: ReactPointerEvent) => void;
  onAddPort: (chassisId: string, connector: string) => void;
  onHoverPort: (text: string | null) => void;
  arranging: boolean;
  portDrag: PortDrag | null;
  onStartPortDrag: (e: ReactPointerEvent, p: JotPlate, box: PortBox) => void;
  onNudgePort: (e: React.KeyboardEvent, p: JotPlate, box: PortBox) => void;
  /** Overrides the plate's test id (the bench names its own). */
  testId?: string;
  /** The name sits on the plate where its layout leaves room, as in a rack, rather than above it. */
  inlineName?: boolean;
  /** Muted words after the name: where a plate on the bench lives. */
  nameNote?: string;
  /** Names each face under its ports (default on); a plate in a rack, one face at a time, leaves it off. */
  captions?: boolean;
  /** Drawn inside the plate after its ports: the bench's push-back control and where a plate came from. */
  children?: ReactNode;
}): JSX.Element {
  const { plate, selected, lit, canDraw, onStartMove, onStartWire, onMoveWire, onEndWire, onAddPort, onHoverPort, arranging, portDrag, onStartPortDrag, onNudgePort, testId, inlineName, nameNote, captions = true, children } = props;
  const byId = new Map(plate.ports.map((p) => [p.id, p]));
  const [over, setOver] = useState(false);
  const arrangeHere = arranging && plate.chassis.model === '';
  const takesPorts = canDraw && plate.chassis.model === '';
  const isPortDrag = (e: React.DragEvent) => takesPorts && e.dataTransfer.types.includes(PORT_DRAG_MIME);
  return (
    <div
      className={'jot-plate' + (plate.isDevice ? ' jot-plate--device' : '') + (selected ? ' jot-plate--selected' : '') + (over ? ' jot-plate--drop' : '') + (arrangeHere ? ' jot-plate--arranging' : '')}
      style={{ left: plate.x, top: plate.y, width: plate.w, height: plate.h }}
      data-testid={testId ?? (plate.isDevice ? 'jot-device' : 'jot-box')}
      onDragOver={(e) => {
        if (!isPortDrag(e)) return;
        e.preventDefault();
        e.stopPropagation();
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        setOver(false);
        if (!isPortDrag(e)) return;
        e.preventDefault();
        e.stopPropagation();
        onAddPort(plate.chassis.id, e.dataTransfer.getData(PORT_DRAG_MIME));
      }}
    >
      <span
        className={inlineName ? 'jot-plate__name jot-plate__name--inline' : 'jot-plate__name'}
        style={inlineName && plate.layout.name.mode !== 'tab' ? { left: plate.layout.name.x, width: plate.layout.name.w } : undefined}
        onPointerDown={(e) => onStartMove(e, plate)}
      >
        {plate.chassis.hostname || 'unnamed'}
        {nameNote ? <span className="jot-plate__note"> · {nameNote}</span> : null}
        {arrangeHere && plate.ports.length > 0 && (
          <span className="jot-plate__caption">
            {' · '}
            {PORT_FACE_VALUES.filter((f) => plate.ports.some((p) => p.face === f)).map(faceWords).join(', ')} · drag a port to move it
          </span>
        )}
      </span>
      {portDrag?.guides.v.map((x) => <span key={`v${x}`} className="plate-guide plate-guide--v" style={{ left: x }} aria-hidden="true" />)}
      {portDrag?.guides.h.map((y) => <span key={`h${y}`} className="plate-guide plate-guide--h" style={{ top: y }} aria-hidden="true" />)}
      {portDrag &&
        (() => {
          const from = plate.layout.byId.get(portDrag.portId);
          return from ? <span className="plate-ghost" style={{ left: from.x, top: from.y, width: from.w, height: from.h }} aria-hidden="true" /> : null;
        })()}
      {plate.layout.boxes.map((box) => {
        const port = byId.get(box.id)!;
        const Glyph = PORT_GLYPHS[box.kind];
        const cabled = port.cable != null;
        // An empty PSU bay (ADR-0050 §4) has no port node to cable: it draws, and takes no lead.
        const empty = 'fitted' in port && port.fitted === false;
        const moves = arrangeHere && movable(plate, box.id);
        const dragging = portDrag?.portId === box.id;
        const left = dragging ? portDrag.px - box.w / 2 : box.x;
        const top = dragging ? portDrag.py - box.h / 2 : box.y;
        return (
          <button
            key={box.id}
            type="button"
            data-jot-port={box.id}
            title={moves ? `${port.label || 'Port'} · drag to move, or use the arrow keys` : portWords(plate, port, cabled, empty, false)}
            className={'jot-port' + (port.label === lit ? ' jot-port--lit' : '') + (moves ? ' jot-port--movable' : '') + (dragging ? ' jot-port--dragging' : '')}
            style={{ left, top, width: box.w, height: box.h }}
            onKeyDown={moves ? (e) => onNudgePort(e, plate, box) : undefined}
            onPointerDown={(e) => (moves ? onStartPortDrag(e, plate, box) : arrangeHere || empty ? e.stopPropagation() : onStartWire(e, plate, box.id))}
            onPointerEnter={() => onHoverPort(portWords(plate, port, cabled, empty, true))}
            onPointerLeave={() => onHoverPort(null)}
            onPointerMove={onMoveWire}
            onPointerUp={onEndWire}
          >
            <Glyph cabled={cabled} scale={box.w / GLYPH_SIZE[box.kind].w} title={port.label} />
          </button>
        );
      })}
      {(captions ? faceCaptions(plate) : []).map((c) => (
        <span key={c.face} className="jot-plate__face" style={{ left: c.x, width: c.w }}>
          {faceWords(c.face)}
        </span>
      ))}
      {children}
    </div>
  );
}

function portWords(plate: JotPlate, port: PortView, cabled: boolean, empty: boolean, named: boolean): string {
  const who = named ? `${plate.chassis.hostname || 'unnamed'} · ` : '';
  const face = port.face !== 'front' ? ` · ${faceWords(port.face)}` : '';
  return `${who}${port.label || 'Port'} · ${connectorName(port.connector)}${face} · ${empty ? 'empty bay' : cabled ? 'cabled' : 'free'}`;
}
