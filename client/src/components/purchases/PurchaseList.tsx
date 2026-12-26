// The list (mockup inv-1a). Someone who sees no prices has rows of another type, so there is
// no Total column to leave empty.

import type { PurchaseList as List } from '../../api/purchases';
import { mayEdit, mayReceive } from '../../api/purchases';
import { EmptyState } from '../ui/EmptyState';
import { PageHeader } from '../ui/PageHeader';
import { CHIPS, fromSummary, lastSlipWords, moneyWords, purchaseName, standing, standingWords, supplierWords, underChip, type Chip } from './model';

export interface PurchaseListProps {
  list: List;
  chip: Chip;
  /** A root Steward's. */
  mayGrant: boolean;
  onChip: (chip: Chip) => void;
  onOpen: (purchase: string) => void;
  onNew: () => void;
  /** Start a purchase from a slip: Receive or Edit. */
  onStart: () => void;
  onAccess: () => void;
  now?: Date;
}

export function PurchaseList({ list, chip, mayGrant, onChip, onOpen, onNew, onStart, onAccess, now }: PurchaseListProps) {
  const edit = mayEdit(list.levels);
  const receive = mayReceive(list.levels);
  const rows: List['rows'][number][] = list.rows;
  const shown = rows.filter((r) => underChip(chip, fromSummary(r)));
  const words = CHIPS.find((c) => c.chip === chip)!.words;
  return (
    <section className="org-page" data-testid="purchase-list">
      <PageHeader
        title="Purchases"
        actions={
          (receive || mayGrant) && (
            <>
              {mayGrant && (
                <button type="button" className="btn btn-quiet" onClick={onAccess}>
                  Who can see purchases
                </button>
              )}
              {receive && (
                <button type="button" className={edit ? 'btn' : 'btn btn-main'} onClick={onStart}>
                  Start from a slip
                </button>
              )}
              {edit && (
                <button type="button" className="btn btn-main" onClick={onNew}>
                  + New purchase
                </button>
              )}
            </>
          )
        }
      />
      {rows.length === 0 ? (
        <EmptyState title="No purchases yet." action={edit ? { label: 'New purchase', onClick: onNew } : receive ? { label: 'Start from a slip', onClick: onStart } : undefined}>
          {edit
            ? 'A purchase holds what was ordered from a supplier and what has arrived.'
            : receive
              ? 'Purchases appear here once someone with Edit adds one, or when you start one from a packing slip.'
              : 'Purchases appear here once someone with Edit adds one.'}
        </EmptyState>
      ) : (
        <>
          <div className="work__kinds purchase__chips" role="group" aria-label="Show">
            {CHIPS.map((c) => (
              <button key={c.chip} type="button" className={c.chip === chip ? 'work__chip work__chip--on' : 'work__chip'} aria-pressed={c.chip === chip} onClick={() => onChip(c.chip)}>
                {c.words} <span className="work__count">{rows.filter((r) => underChip(c.chip, fromSummary(r))).length}</span>
              </button>
            ))}
          </div>
          {shown.length === 0 ? (
            <p className="home__muted">Nothing under {words}.</p>
          ) : (
            <table className="org-table purchase-table purchase-table--list">
              <thead>
                <tr>
                  <th>Purchase</th>
                  <th>Supplier</th>
                  <th>For</th>
                  <th>Standing</th>
                  <th>Last slip</th>
                  {list.kind === 'full' && <th className="purchase__num">Total</th>}
                </tr>
              </thead>
              <tbody>
                {shown.map((r) => {
                  const s = standing(fromSummary(r));
                  const total = 'total' in r ? (r as { total: { amount: string; currency: string } | null }).total : undefined;
                  const last = lastSlipWords(r, now);
                  return (
                    <tr key={r.id} data-testid="purchase-row">
                      <td className="purchase__c-name">
                        <button type="button" className="org-link purchase__open" onClick={() => onOpen(r.id)}>
                          {purchaseName(r.poNumber)}
                        </button>
                      </td>
                      <td className="purchase__c-supplier">{supplierWords(r)}</td>
                      <td className="purchase__c-for">{r.useAt.join(', ')}</td>
                      <td className={`purchase__c-standing purchase__standing purchase__standing--${s}`}>{standingWords(s, r.owed)}</td>
                      {/* A bare date needs its word where there is no column heading (phone); "Due" has one. */}
                      <td className="purchase__c-last" data-label={last === '' || last.startsWith('Due') ? undefined : 'Last slip'}>
                        {last}
                      </td>
                      {list.kind === 'full' && <td className={total ? 'purchase__c-total purchase__num' : 'purchase__c-total purchase__num purchase__c-unknown'}>{total ? moneyWords(total.amount, total.currency) : 'Not known'}</td>}
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </>
      )}
    </section>
  );
}
