// A relational filter carried to the canvas (sign-off d48): what matched and the paths between stay lit, the rest
// takes the phantom fade through the same key fade the Power lens uses (`powerFade.tsx`). A chip in the tool row
// names the filter; its ✕ clears it. Nothing is hidden, only faded.

import './fullFilter.css';

export interface FilterLit {
  /** The words, as the chip names them. */
  line: string;
  /** Canonical device ids and cable ids kept lit (`relate.ts`'s `canvasKeys`). */
  keys: ReadonlySet<string>;
  count: number;
}

export function FilterChip({ lit, onClear }: { lit: FilterLit; onClear: () => void }) {
  return (
    <span className="shell-chip filter-chip" data-testid="filter-chip">
      <span className="filter-chip__text" title={lit.line}>
        Filter · {lit.line} · {lit.count}
      </span>
      <button type="button" className="shell-chip__link filter-chip__x" aria-label={`Clear the filter ${lit.line}`} onClick={onClear}>
        <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
          <path d="M1 1 9 9M9 1 1 9" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
        </svg>
      </button>
    </span>
  );
}
