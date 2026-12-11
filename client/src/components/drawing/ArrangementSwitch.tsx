// The Diagram view's "By cable | By network" switch, in the tool row beside the lenses (ADR-0095 decision 1). It
// is drawn as the lens group is: one frame, the chosen half lit. It is not a view: the view bar keeps its views.

import { DIAGRAM_ARRANGEMENTS, DIAGRAM_ARRANGEMENT_LABEL, type DiagramArrangement } from './diagramStyle';
import { hint } from '../shell/hints';

const WHY: Record<DiagramArrangement, string> = {
  by_cable: 'Boxes joined by their cables.',
  by_network: 'Boxes hung from a band per network: one line per interface, a dot where it joins.',
};

export function ArrangementSwitch({ value, onChange }: { value: DiagramArrangement; onChange: (next: DiagramArrangement) => void }) {
  return (
    <div className="shell-bar__lenses" role="group" aria-label="Arrange the diagram" data-testid="arrangement-switch">
      {DIAGRAM_ARRANGEMENTS.map((a) => (
        <button
          key={a}
          type="button"
          aria-pressed={a === value}
          className={a === value ? 'shell-lens shell-lens--on' : 'shell-lens'}
          data-testid={`arrangement-${a}`}
          {...hint(DIAGRAM_ARRANGEMENT_LABEL[a], WHY[a])}
          onClick={() => onChange(a)}
        >
          {DIAGRAM_ARRANGEMENT_LABEL[a]}
        </button>
      ))}
    </div>
  );
}
