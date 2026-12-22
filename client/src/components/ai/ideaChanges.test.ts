import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { parseIdea, parseOperations, type AiIdea, type IdeaOperation } from '../../api/ai';
import { AiIdeasPanel } from './AiIdeas';
import { HELD_BACK, ideaChangeGroups, type ChangeReaders } from './ideaChangeRows';

const D1 = 'device:01ARZ3NDEKTSV4RRFFQ69G5FAV';
const D2 = 'device:01ARZ3NDEKTSV4RRFFQ69G5FAX';
const DOC = 'doc:01ARZ3NDEKTSV4RRFFQ69G5FAW';

const readers: ChangeReaders = {
  nameOf: (id) => ({ [D1]: 'core-sw-02', [D2]: 'old-ap' })[id] ?? null,
  oldValueOf: (element, field) => (element === D1 && field === 'management_address' ? '10.0.0.2' : element === D1 ? '' : null),
};

const ops: IdeaOperation[] = [
  { op: 'set', element: D1, field: 'management_address', value: '10.9.9.9', hidden: false },
  { op: 'set', element: D1, field: 'vlan', value: 50, hidden: false },
  { op: 'set', element: DOC, field: 'body', value: '', hidden: true },
  { op: 'remove', element: D2 },
  { op: 'add_node', kind: 'MaintenancePlan', name: 'p', fields: [{ field: 'notes', value: 'step one\nstep two\nstep three', hidden: false }] },
  { op: 'add_edge', kind: 'cable', from: D1, to: 'p', name: null, fields: [] },
];

describe('what accepting an AI design idea changes', () => {
  it('lists each operation: the thing, the field, what it held and what it will hold', () => {
    const groups = ideaChangeGroups(ops, readers);
    expect(groups.map((g) => g.heading)).toEqual([
      'Changes core-sw-02',
      'Changes a doc not in the design',
      'Removes old-ap',
      'Adds a MaintenancePlan “p”',
      'Draws a cable from core-sw-02 to p',
    ]);
    // Two fields set one after another on one thing are one group.
    expect(groups[0]!.rows).toMatchObject([
      { label: 'management address', before: '10.0.0.2', after: '10.9.9.9' },
      { label: 'VLAN', before: '', after: '50' },
    ]);
    // A value the server held back is said so, never shown.
    expect(groups[1]!.rows[0]).toMatchObject({ before: '', held: HELD_BACK });
  });

  it('shows added text whole, line breaks and all, not its first line', () => {
    const add = ideaChangeGroups(ops, readers)[3]!;
    expect(add.rows[0]).toMatchObject({ before: null, after: 'step one\nstep two\nstep three' });
  });

  it('is read from the server as written, and one that is not an operation Fathom knows is left out', () => {
    expect(parseOperations([{ op: 'set', element: D1, field: 'name', value: null }, { op: 'format_disk' }, 7, null])).toEqual([
      { op: 'set', element: D1, field: 'name', value: null, hidden: false },
    ]);
    expect(parseIdea({ id: 'I', version: 1, state: 'open' }).operations).toEqual([]);
  });

  it('is on the panel beside Accept: old value struck, new value after it', () => {
    const idea = { id: 'I1', key: 'K', owner: 'A', ownerName: 'Key Maker', title: 'Fix a label', why: '', steps: [], changes: 6, preview: null, operations: ops, createdAt: 0, state: 'open', decidedBy: null, decidedAt: null, version: 1 } as AiIdea;
    const html = renderToStaticMarkup(
      createElement(AiIdeasPanel, {
        organisationId: 'O',
        designId: 'D',
        state: { ideas: [idea], open: [idea], targets: new Set<string>(), plan: [], planOpen: [], reload: () => undefined },
        nameOf: readers.nameOf,
        oldValueOf: readers.oldValueOf,
        canDraw: true,
      }),
    );
    expect(html).toContain('data-testid="ai-idea-changes"');
    expect(html).toContain('Everything it changes (6 operations)');
    expect(html).toMatch(/ai-diff__old">10\.0\.0\.2<.*ai-diff__new">10\.9\.9\.9</);
    expect(html).toContain(HELD_BACK);
    expect(html.indexOf('ai-idea-changes')).toBeLessThan(html.indexOf('btn btn-main'));
  });
});
