// The pages of a document (`documents.ts`): the title and facts on the first, the table with its head on every
// page that has rows, and the foot. Everything is React text.

import { dayWords, isoDay } from '../components/purchases/model';
import type { DocumentCell, DocumentPageRows, DocumentRow, DocumentSheet } from './documents';
import { pageHeightMm, pageWidthMm, type PaperSize } from './paper';

function Title({ sheet }: { sheet: DocumentSheet }) {
  return (
    <div className="printed-title">
      {sheet.title}
      {sheet.marks.map((m) => (
        <span key={m} className="printed-mark">
          {m}
        </span>
      ))}
    </div>
  );
}

function Head({ sheet, first, rowId }: { sheet: DocumentSheet; first: boolean; rowId?: string }) {
  return (
    <div className={first ? 'printed-head' : 'printed-head printed-head--next'} data-row-id={rowId}>
      <div className="printed-head__top">
        <Title sheet={sheet} />
        {sheet.organisation !== null && <div className="printed-org">{sheet.organisation}</div>}
      </div>
      {first && (
        <>
          <dl className="printed-facts">
            {sheet.facts.map((f) => (
              <div key={f.label} className={f.wide ? 'printed-facts__wide' : undefined}>
                <dt>{f.label}</dt>
                <dd>{f.value}</dd>
              </div>
            ))}
          </dl>
          {sheet.columns.length > 0 && <div className="printed-label">Lines</div>}
        </>
      )}
    </div>
  );
}

function Cell({ cell }: { cell: DocumentCell }) {
  if (typeof cell === 'string') return <>{cell}</>;
  if ('serials' in cell) {
    return (
      <div className="printed-serials">
        {cell.serials.map((s, i) => (
          <span key={i}>{s}</span>
        ))}
      </div>
    );
  }
  return (
    <>
      {cell.lines.map((line, i) => (
        <div key={i} className={i > 0 ? 'printed-sub' : undefined}>
          {line}
        </div>
      ))}
    </>
  );
}

function Table({ sheet, rows, rowIds }: { sheet: DocumentSheet; rows: readonly DocumentRow[]; rowIds?: string }) {
  const id = (name: string) => (rowIds === undefined ? undefined : `${rowIds}:${name}`);
  return (
    <table className="printed-table">
      <colgroup>
        {sheet.columns.map((c) => (
          <col key={c.head} style={{ width: `${c.width}%` }} />
        ))}
      </colgroup>
      <thead>
        <tr data-row-id={id('thead')}>
          {sheet.columns.map((c) => (
            <th key={c.head} className={c.num ? 'printed-num' : undefined}>
              {c.head}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {rows.map((row, i) => (
          <tr key={i} className={row.total ? 'printed-total' : undefined} data-row-id={id(`r${i}`)}>
            {row.cells.map((cell, j) => (
              <td key={j} className={sheet.columns[j]?.num ? 'printed-num' : undefined}>
                <Cell cell={cell} />
              </td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function Tail({ sheet, rowId }: { sheet: DocumentSheet; rowId?: string }) {
  if (sheet.notes.length === 0) return null;
  return (
    <div className="printed-tail" data-row-id={rowId}>
      {sheet.notes.map((n) => (
        <p key={n}>{n}</p>
      ))}
    </div>
  );
}

/** Every part unsplit, for the measuring pass. */
export function DocumentMeasure({ sheet, index }: { sheet: DocumentSheet; index: number }) {
  return (
    <div>
      <Head sheet={sheet} first rowId={`${index}:head`} />
      <Head sheet={sheet} first={false} rowId={`${index}:cont`} />
      {sheet.rows.length > 0 && <Table sheet={sheet} rows={sheet.rows} rowIds={String(index)} />}
      <Tail sheet={sheet} rowId={`${index}:tail`} />
    </div>
  );
}

export interface DocumentPageProps {
  sheet: DocumentSheet;
  content: DocumentPageRows;
  paper: PaperSize;
  printedAt: Date;
  page: number;
  of: number;
}

export function DocumentPage({ sheet, content, paper, printedAt, page, of }: DocumentPageProps) {
  return (
    <div className="print-page print-page--doc" style={{ width: `${pageWidthMm(paper)}mm`, height: `${pageHeightMm(paper)}mm` }} data-testid="print-page">
      <div className="print-page__content">
        <Head sheet={sheet} first={page === 1} />
        {content.rows.length > 0 && <Table sheet={sheet} rows={content.rows.map((i) => sheet.rows[i]!)} />}
        {content.tail && <Tail sheet={sheet} />}
      </div>
      <div className="printed-foot">
        <span>Printed from Fathom, {dayWords(isoDay(printedAt.getTime() / 1000))}</span>
        <span data-testid="print-page-of">
          Page {page} of {of}
        </span>
      </div>
    </div>
  );
}
