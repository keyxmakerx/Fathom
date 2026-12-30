import { Handle, Position } from '@xyflow/react';
import type { Node, NodeProps } from '@xyflow/react';

import { CheckBadge } from '../checks/CheckBadge';
import { PlannedAddressMark } from '../checks/PlannedMark';
import { BOX_H, BOX_W, roleCode, type Side } from './freeLayout';
import { EditableName } from './NameEdit';
import { useGripDrag, type GripDrag } from './useGripDrag';

/** ADR-0060 step 7: a box with no rack, no model yet. A selected one shows a hollow square on
 * each edge, the same shape as a free port: drag one to draw a line, click one to add a box. */
export interface FreeBoxNodeData extends Record<string, unknown> {
  name: string;
  role: string | null;
  /** A catalogued box names its model rather than a role code. */
  model?: string;
  /** Show the four edge squares (one box selected, and a person who can draw). */
  squares: boolean;
  onSquare: (side: Side, drag: GripDrag, cancelled: boolean) => void;
  onSquareMove: (side: Side, drag: GripDrag) => void;
  /** #444: a unit of an HA pair not placed yet, drawn beside the pair's unit it names. */
  pairOf?: string;
}

export type FreeBoxNodeType = Node<FreeBoxNodeData, 'freeBox'>;

const SIDES: readonly { side: Side; position: Position }[] = [
  { side: 't', position: Position.Top },
  { side: 'r', position: Position.Right },
  { side: 'b', position: Position.Bottom },
  { side: 'l', position: Position.Left },
];

function EdgeSquare({ side, data }: { side: Side; data: FreeBoxNodeData }) {
  const onDown = useGripDrag({
    onMove: (drag) => data.onSquareMove(side, drag),
    onEnd: (drag, cancelled) => data.onSquare(side, drag, cancelled),
  });
  return (
    <button
      type="button"
      className={`free-square free-square--${side} nodrag nopan`}
      aria-label={`Draw a line or add a box from the ${{ t: 'top', r: 'right', b: 'bottom', l: 'left' }[side]} edge`}
      title="Drag to draw a line. Click to add a box."
      onPointerDown={onDown}
    />
  );
}

export function FreeBoxNode({ id, data, selected }: NodeProps<FreeBoxNodeType>) {
  return (
    <div
      className={['free-box', selected ? 'free-box--selected' : '', data.pairOf !== undefined ? 'free-box--unplaced' : ''].filter(Boolean).join(' ')}
      style={{ width: BOX_W, height: BOX_H }}
    >
      {/* Not by colour alone: a dashed outline and these words say it is not placed yet. */}
      {data.pairOf !== undefined ? (
        <span className="free-box__tag" title={`A unit of the same HA pair as ${data.pairOf}. Drag it to place it, or put it in a rack.`}>
          Not placed yet
        </span>
      ) : null}
      <CheckBadge id={id.replace(/^free:/, '')} />
      <PlannedAddressMark deviceId={id.replace(/^free:/, '')} />
      <EditableName target={{ kind: 'chassis', id: id.replace(/^free:/, '') }} text={data.name === 'unnamed' ? '' : data.name} className="free-box__name">
        {data.name}
      </EditableName>
      {/* A catalogued box names its model, in grey under the name; an uncatalogued one its role code. */}
      <span className="free-box__code">{data.model ? data.model : roleCode(data.role)}</span>
      {SIDES.map(({ side, position }) => (
        <Handle key={side} id={side} type="source" position={position} isConnectable={false} className="free-handle" />
      ))}
      {data.squares && SIDES.map(({ side }) => <EdgeSquare key={side} side={side} data={data} />)}
    </div>
  );
}
