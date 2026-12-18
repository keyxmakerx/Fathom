// The Where bar, above everything: site, then row, then rack. Counts, lists and search all follow it.

import { hasWhere, type Where, type WhereOptions } from './placeIndex';

export interface WhereBarProps {
  where: Where;
  options: WhereOptions;
  onChange: (w: Where) => void;
  /** Verify (ADR-0094): count what the bar points at. `why` greys it with a reason; `message` says why a start was refused. */
  verify?: { words: string; why?: string; onStart: () => void; message?: string | null };
}

export function WhereBar({ where, options, onChange, verify }: WhereBarProps) {
  const set = (patch: Partial<Where>) => onChange({ ...where, ...patch });
  return (
    <div className="inv-where" role="group" aria-label="Where" title="Counts, lists and search all follow this.">
      <span className="inv-where__label">Where</span>
      <select aria-label="Site" value={where.site} onChange={(e) => onChange({ site: e.currentTarget.value, row: '', rack: '' })}>
        <option value="">All sites</option>
        {options.sites.map((s) => (
          <option key={s} value={s}>
            {s}
          </option>
        ))}
      </select>
      {where.site !== '' ? (
        <>
          <span className="inv-where__sep" aria-hidden="true">
            ›
          </span>
          <select aria-label="Row" value={where.row} onChange={(e) => set({ row: e.currentTarget.value, rack: '' })}>
            <option value="">All rows</option>
            {options.rows.map((r) => (
              <option key={r} value={r}>
                {r}
              </option>
            ))}
          </select>
          <span className="inv-where__sep" aria-hidden="true">
            ›
          </span>
          <select aria-label="Rack" value={where.rack} onChange={(e) => set({ rack: e.currentTarget.value })}>
            <option value="">All racks</option>
            {options.racks.map((r) => (
              <option key={r} value={r}>
                {r}
              </option>
            ))}
          </select>
        </>
      ) : null}
      {hasWhere(where) ? (
        <button type="button" className="inv-where__clear" onClick={() => onChange({ site: '', row: '', rack: '' })}>
          Clear ✕
        </button>
      ) : null}
      <span className="inv-where__grow" />
      {verify ? (
        <button
          type="button"
          className="inv-where__verify"
          disabled={verify.why !== undefined}
          title={verify.why ?? `Count ${verify.words} against the records`}
          onClick={verify.onStart}
        >
          Verify here
        </button>
      ) : null}
      {verify?.message ? (
        <span className="inv-corr__refused" role="alert">
          {verify.message}
        </span>
      ) : null}
      <span className="inv-where__note">Counts, lists and search all follow this.</span>
    </div>
  );
}
