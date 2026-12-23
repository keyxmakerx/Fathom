import type { Node, NodeProps } from '@xyflow/react';

/** #444 option A: one band round the units of an HA pair. It names the pair and its traffic
 * groups, and holds the floating addresses, which belong to whichever unit is active and so to
 * neither box. Nothing selects or moves it: the units move, and it follows them. */
export interface PairBandNodeData extends Record<string, unknown> {
  name: string;
  groups: string[];
  floats: string[];
  /** One unit's chassis id: the trace marks a step at the pair on the band, through it. */
  unit: string;
  w: number;
  h: number;
}

export type PairBandNodeType = Node<PairBandNodeData, 'pairBand'>;

/** How many floating addresses the band lists before it counts the rest. */
const FLOATS_SHOWN = 3;

export function pairBandTitle(d: Pick<PairBandNodeData, 'name' | 'groups'>): string {
  return ['HA pair', d.name, ...d.groups].join(' · ');
}

export function floatsText(floats: readonly string[]): string {
  const shown = floats.slice(0, FLOATS_SHOWN);
  const more = floats.length - shown.length;
  return `float ${shown.join(', ')}${more > 0 ? ` and ${more} more` : ''}`;
}

export function PairBandNode({ data }: NodeProps<PairBandNodeType>) {
  return (
    <div className="pair-band" data-pair-unit={data.unit} style={{ width: data.w, height: data.h }}>
      <span className="pair-band__title">{pairBandTitle(data)}</span>
      {data.floats.length > 0 ? <span className="pair-band__floats">{floatsText(data.floats)}</span> : null}
    </div>
  );
}
