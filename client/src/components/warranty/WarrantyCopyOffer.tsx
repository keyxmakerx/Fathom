import type { FieldDefView } from '../../document/fields';
import type { Document } from '../../document/model';
import { copyWarrantyDates, warrantyCopies } from '../../document/stock';
import './warranty.css';

/** ADR-0110: dates kept in a custom "Warranty end" field, copied into the built-in one. Shown only while there is
 * something left to copy, to someone who can draw. */
export function WarrantyCopyOffer({
  doc,
  defs,
  canDraw,
  apply,
  actor,
}: {
  doc: Document;
  defs: readonly FieldDefView[];
  canDraw: boolean;
  apply: (next: Document) => void;
  actor?: { actor: string };
}) {
  const count = canDraw ? warrantyCopies(doc, defs).length : 0;
  if (count === 0) return null;
  return (
    <div className="warranty-copy" data-testid="warranty-copy">
      <span>You have dates in your own warranty field. Copying fills only the empty ones and keeps your field.</span>
      <button type="button" onClick={() => apply(copyWarrantyDates(doc, defs, actor))}>
        Copy {count === 1 ? '1 date' : `${count} dates`} into Warranty ends
      </button>
    </div>
  );
}
