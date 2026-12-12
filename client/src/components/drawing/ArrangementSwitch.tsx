// The Diagram view's "By cable | By network" switch, in the tool row beside the lenses (ADR-0095 decision 1). It
// is drawn as the lens group is: one frame, the chosen half lit. It is not a view: the view bar keeps its views.

import { DIAGRAM_ARRANGEMENTS, DIAGRAM_ARRANGEMENT_LABEL, type DiagramArrangement } from './diagramStyle';
import { Segmented } from '../shell/Segmented';

const WHY: Record<DiagramArrangement, string> = {
  by_cable: 'Boxes joined by their cables.',
  by_network: 'Boxes hung from a band per network: one line per interface, a dot where it joins.',
};

export function ArrangementSwitch({ value, onChange }: { value: DiagramArrangement; onChange: (next: DiagramArrangement) => void }) {
  return (
    <Segmented
      label="Arrange the diagram"
      testId="arrangement-switch"
      optionTestId={(a) => `arrangement-${a}`}
      options={DIAGRAM_ARRANGEMENTS}
      words={DIAGRAM_ARRANGEMENT_LABEL}
      why={WHY}
      value={value}
      onChange={onChange}
    />
  );
}
