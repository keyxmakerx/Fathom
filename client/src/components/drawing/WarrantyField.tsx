// ADR-0110: the last day of a fitted chassis's, card's or power supply's warranty, in the editor.

import { dayWords } from '../purchases/model';
import { WarrantySoon } from '../warranty/WarrantySoon';
import { ABSENT, type EditorActions } from './contract';
import { EditableValue } from './editorFields';
import '../warranty/warranty.css';

export function WarrantyField({ id, end, actions }: { id: string; end: string | undefined; actions: EditorActions }) {
  const edit = actions.onEdit;
  if (!end && !edit) return null;
  const set = (value: string | null) => edit!({ kind: 'warranty', id, value });
  return (
    <div className="drawing-editor__field" data-testid="warranty-field">
      <div className="drawing-editor__field-label">Warranty ends</div>
      {/* One element after the label, so the device panel keeps it on the label's row. */}
      <div className="warranty-value">
        <EditableValue value={end ?? ''} shown={end ? dayWords(end) : undefined} placeholder={ABSENT} editorKind="date" onCommit={edit ? set : undefined} />
        {end && edit ? (
          <button type="button" className="btn-quiet" aria-label="Clear the warranty date" onClick={() => set(null)}>
            Clear
          </button>
        ) : null}
        <WarrantySoon end={end} />
      </div>
    </div>
  );
}
