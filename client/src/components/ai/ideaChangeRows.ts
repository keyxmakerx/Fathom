// What accepting an AI design idea does, field by field (audit 2026-12-21 section 2): the thing, the field, what it
// held and what it will hold. Pure: the operations come from the server as the AI wrote them, the old values from
// the design as it stands.

import type { IdeaField, IdeaOperation } from '../../api/ai';
import { fieldWord } from '../../api/aiPlanIdeas';
import type { DiffLine } from './parts';

/** Said in place of a value the server held back because it looks like a password or key. */
export const HELD_BACK = 'Not shown: it looks like a password or key';

/** One thing's changes: a heading naming what is done to what, and the fields under it. */
export interface ChangeGroup {
  key: string;
  verb: 'changes' | 'removes' | 'adds' | 'links';
  heading: string;
  rows: DiffLine[];
}

export interface ChangeReaders {
  /** The name a thing has in this design, or null when it is not there. */
  nameOf: (id: string) => string | null;
  /** What the field holds now, as text: '' when unset, null when the thing is not in the design. */
  oldValueOf: (element: string, field: string) => string | null;
}

/** A value as it reads on a line: text as written (line breaks kept), numbers and truth words as words, a list or
 * record as JSON, nothing as ''. */
export function valueText(v: unknown): string {
  if (v === null || v === undefined) return '';
  if (typeof v === 'string') return v;
  if (typeof v === 'boolean') return v ? 'yes' : 'no';
  if (typeof v === 'number') return String(v);
  return JSON.stringify(v);
}

const ID = /^([a-z-]+):[0-9A-HJKMNP-TV-Z]{26}$/;

/** What an end or element reads as: its name in the design; a name the change itself gave; or its kind. */
function called(id: string, r: ChangeReaders): string {
  const named = r.nameOf(id);
  if (named !== null && named !== '') return named;
  const m = ID.exec(id);
  return m ? `a ${m[1]!.replace(/-/g, ' ')} not in the design` : id;
}

function fieldLines(prefix: string, fields: readonly IdeaField[]): DiffLine[] {
  return fields.map((f, n) => ({
    key: `${prefix}:${f.field}:${n}`,
    label: fieldWord(f.field),
    before: null,
    after: f.hidden ? '' : valueText(f.value),
    ...(f.hidden ? { held: HELD_BACK } : {}),
  }));
}

/** The operations as groups, in the order the AI sent them; fields set one after another on one thing are one group. */
export function ideaChangeGroups(ops: readonly IdeaOperation[], r: ChangeReaders): ChangeGroup[] {
  const groups: ChangeGroup[] = [];
  ops.forEach((op, i) => {
    if (op.op === 'set') {
      const prev = groups[groups.length - 1];
      const row: DiffLine = {
        key: `${i}:${op.field}`,
        label: fieldWord(op.field),
        before: r.oldValueOf(op.element, op.field) ?? '',
        after: op.hidden ? '' : valueText(op.value),
        ...(op.hidden ? { held: HELD_BACK } : {}),
      };
      if (prev && prev.verb === 'changes' && prev.key === `set:${op.element}`) prev.rows.push(row);
      else groups.push({ key: `set:${op.element}`, verb: 'changes', heading: `Changes ${called(op.element, r)}`, rows: [row] });
    } else if (op.op === 'remove') {
      groups.push({ key: `${i}:remove`, verb: 'removes', heading: `Removes ${called(op.element, r)}`, rows: [] });
    } else if (op.op === 'add_node') {
      groups.push({ key: `${i}:add`, verb: 'adds', heading: `Adds a ${op.kind}${op.name ? ` “${op.name}”` : ''}`, rows: fieldLines(String(i), op.fields) });
    } else {
      groups.push({
        key: `${i}:link`,
        verb: 'links',
        heading: `Draws a ${op.kind} from ${called(op.from, r)} to ${called(op.to, r)}`,
        rows: fieldLines(String(i), op.fields),
      });
    }
  });
  // A set group's key is its element, so two runs on one element separated by something else stay two groups.
  return groups.map((g, n) => ({ ...g, key: `${n}:${g.key}` }));
}
