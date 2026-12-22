// Beside Accept on an AI design idea: every operation it makes, as the thing, the field, the old value struck and
// the new one in the plan colour (the pattern the IP plan idea cards use, `DiffRows`). The AI wrote all of it, so it
// is shown whole, long text and plan steps included, and never as more than text.

import type { AiIdea } from '../../api/ai';
import { plural } from '../../util/words.ts';
import { ideaChangeGroups, type ChangeReaders } from './ideaChangeRows';
import { DiffRows } from './parts';

export function IdeaChanges({ idea, readers }: { idea: AiIdea; readers: ChangeReaders }) {
  if (idea.operations.length === 0) return null;
  const groups = ideaChangeGroups(idea.operations, readers);
  return (
    <section className="ai-idea__changes" data-testid="ai-idea-changes" aria-label="Everything accepting this changes">
      <div className="ai-idea__changes-h">Everything it changes ({plural(idea.operations.length, 'operation', 'operations')})</div>
      <ol className="ai-idea__changes-list">
        {groups.map((g) => (
          <li key={g.key} className={`ai-idea__change ai-idea__change--${g.verb}`} data-testid="ai-idea-change">
            <div className="ai-idea__change-h">{g.heading}</div>
            <DiffRows rows={g.rows} />
          </li>
        ))}
      </ol>
    </section>
  );
}
