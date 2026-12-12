// INV-4 (#377): spares on the firmware pages. A model's page lists its spares under its devices, read the way
// `stock.spare.behind-chosen-version` reads them; the Firmware list says how many spares are behind, by model.
import { STATE_WORD, sparesBehind, type FwModelRow } from '../../document/firmware';
import type { Document } from '../../document/model';
import { STATE_LABEL, type StockState } from '../../document/stock';
import { StateMark } from './parts';

const stateWord = (s: string): string => STATE_LABEL[s as StockState] ?? s;

/** Spare-specific notes: a version with no scheme says why it is not ordered. */
function spareNote(state: string): string {
  if (state === 'not-recorded') return 'type it on the spare in Parts › On hand';
  if (state === 'unclear') return 'no version scheme for this model: choose one on a device of it';
  return '';
}

export function SpareRows({ row }: { row: FwModelRow }) {
  if (row.spares.length === 0) return null;
  return (
    <div className="fw-table fw-device-table fw-spare-table" role="table" aria-label={`Spares of ${row.model}`} data-testid="firmware-spares">
      <div className="fw-row fw-row--head" role="row">
        <span role="columnheader">Spare</span>
        <span role="columnheader">Carries</span>
        <span role="columnheader">Status</span>
        <span role="columnheader">Note</span>
        <span role="columnheader">Where</span>
      </div>
      {row.spares.map(({ spare, state }) => {
        return (
          <div key={spare.itemId} className="fw-row" role="row">
            <span role="cell">
              {spare.title}
              {spare.serial ? <span className="fw-muted fw-mono"> {spare.serial}</span> : null}
            </span>
            <span role="cell" className={spare.version ? 'fw-mono' : 'fw-muted'}>
              {spare.version || 'not known'}
            </span>
            <span role="cell">
              <StateMark state={state} word={state === 'not-recorded' ? 'Not known' : state === 'current' ? 'On chosen' : STATE_WORD[state]} />
            </span>
            <span role="cell" className="fw-muted">
              {spareNote(state)}
            </span>
            <span role="cell" className="fw-muted">
              {stateWord(spare.stockState)}
            </span>
          </div>
        );
      })}
    </div>
  );
}

/** The Firmware list's foot: spares behind, each model a link to its page. Nothing when none is. */
export function SparesBehindLine({ doc, onOpenModel }: { doc: Document; onOpenModel: (model: string) => void }) {
  const lines = sparesBehind(doc);
  if (lines.length === 0) return null;
  const byModel = new Map<string, number>();
  for (const l of lines) byModel.set(l.spare.model, (byModel.get(l.spare.model) ?? 0) + 1);
  return (
    <p className="fw-foot fw-amber" data-testid="firmware-spares-behind">
      <span>
        {lines.length} {lines.length === 1 ? 'spare is' : 'spares are'} behind their model’s chosen version:{' '}
        {[...byModel].sort(([a], [b]) => a.localeCompare(b)).map(([model, n], k) => (
          <span key={model}>
            {k > 0 ? ', ' : ''}
            <button type="button" className="fw-link" onClick={() => onOpenModel(model)}>
              {model}
            </button>
            {n > 1 ? ` × ${n}` : ''}
          </span>
        ))}
      </span>
    </p>
  );
}
