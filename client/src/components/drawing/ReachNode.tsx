import { Handle, Position } from '@xyflow/react';

import { REACH_HANDLE } from './rackReach';

/** A rack's reach (`rackReach.ts`): nothing drawn, only the handle the cables drawn whole near it hang on. */
export function ReachNode() {
  return <Handle type="source" position={Position.Left} id={REACH_HANDLE} isConnectable={false} />;
}
