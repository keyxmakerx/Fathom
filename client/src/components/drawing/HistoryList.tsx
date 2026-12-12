// UI review r1 (ui-r1-editor-lens): one History list for a thing's changes, drawn by the device panel's History tab
// on the canvas and by Inventory's page, which is the same panel at full width.

import { createContext, useContext } from 'react';

import type { Document } from '../../document/model';
import { whoWord } from '../collab/changesSince';
import { historyOf, type HistoryLine } from '../inventory/kinds';

/** The open design, for the lines of a History tab. Absent: the panel draws no History tab. */
export const ElementHistoryContext = createContext<{ doc: Document; accountId: string | null; designId?: string } | null>(null);

/** True where a History tab can be drawn (a design is open). */
export function useHistoryShown(): boolean {
  return useContext(ElementHistoryContext) != null;
}

/** The changes to `ids`, newest first, with `extra` lines (a cable's dismissed corrections) among them. */
export function HistoryList({ ids, extra = [] }: { ids: readonly string[]; extra?: readonly HistoryLine[] }) {
  const ctx = useContext(ElementHistoryContext);
  if (ctx == null) return null;
  const lines = [...historyOf(ctx.doc, ids), ...extra].sort((a, b) => b.when - a.when);
  return (
    <ul className="history-list" data-testid="history-list">
      {lines.length === 0 ? <li className="history-list__none">No changes recorded.</li> : null}
      {lines.map((l, i) => (
        <li key={i}>
          <span>{plainLabel(l.label)}</span>
          <span className="history-list__who">
            {l.who ? whoWord(l.who, ctx.accountId, ctx.designId) : ''} · {l.when ? new Date(l.when).toLocaleString('en-GB', { day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit' }) : ''}
          </span>
        </li>
      ))}
    </ul>
  );
}

/** A batch label turned into words: "set Device.management_address" becomes "Changed management address". */
export function plainLabel(label: string): string {
  const set = /^set (?:\w+\.)?(\w+)$/.exec(label);
  if (set) return `Changed ${set[1]!.replace(/_/g, ' ')}`;
  const fixed: Record<string, string> = {
    'set field': 'Changed a field value',
    'add field': 'Added a field',
    'rename field': 'Renamed a field',
    'remove field': 'Removed a field',
    tag: 'Tagged',
    untag: 'Removed a tag',
    'add note': 'Added a note',
    'remove note': 'Removed a note',
  };
  if (fixed[label]) return fixed[label]!;
  if (/^create /.test(label)) return 'Created';
  return label.charAt(0).toUpperCase() + label.slice(1);
}
