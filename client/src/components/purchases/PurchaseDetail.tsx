// One purchase (mockups inv-3a and inv-3b). The price columns are drawn only from a
// `FullPurchase`; a receiver's type has nothing to draw them from.

import type { ReactNode } from 'react';

import { mayEdit, type FullPurchase, type PricedLine, type Purchase, type ReceiverLine, type Level } from '../../api/purchases';
import { BackButton } from '../ui/NavButtons';
import { dayWords, fromPurchase, isoDay, moneyWords, purchaseName, standing, standingWords, supplierWords, timesQuantity } from './model';

export const RECEIVER_SENTENCE = 'You can receive on this purchase. Prices are shown to people with Purchases access.';

const CONDITION_WORDS = { '': 'Not said', new: 'New', refurbished: 'Refurbished', used: 'Used' } as const;

export interface PurchaseDetailProps {
  purchase: Purchase;
  levels: readonly Level[];
  busy: boolean;
  onBack: () => void;
  onEdit: () => void;
  /** Set by the part that records slips; absent, there is no button. */
  onReceive?: () => void;
  onLine: (line: string | 'new') => void;
  onTurn: (turn: 'close' | 'reopen' | 'void') => void;
  onEmptyContact: () => void;
  notes?: ReactNode;
  lineForm?: ReactNode;
  files?: ReactNode;
}

export const purchaseTitle = (p: Purchase): string => `${purchaseName(p.poNumber)} · ${supplierWords(p)}`;

export function PurchaseDetail({ purchase: p, levels, busy, onBack, onEdit, onReceive, onLine, onTurn, onEmptyContact, notes, lineForm, files }: PurchaseDetailProps) {
  const edit = mayEdit(levels);
  const stand = fromPurchase(p);
  const s = standing(stand);
  const places = [...new Set(p.lines.map((l) => l.useAt).filter((x) => x !== ''))];
  const facts: [string, string, boolean?][] = [
    ['Ordered', dayWords(p.orderedOn)],
    ['Supplier order', p.supplierOrder, true],
    ['Deliver to', p.deliverTo],
    ['For use at', places.join(', ')],
  ];
  if (p.dueOn !== '') facts.push(['Due', dayWords(p.dueOn)]);
  if (p.reference !== '') facts.push(['Reference', p.reference]);
  if (p.contact !== '') facts.push(['Contact', p.contact]);
  const voided = p.state === 'voided';
  return (
    <section className="org-page" data-testid="purchase-page">
      <header className="page-head">
        <div className="page-head__row">
          <BackButton to="Purchases" onClick={onBack} />
          <h2 className="page-head__title">
            {purchaseTitle(p)} <span className={`purchase__standing purchase__standing--${s} purchase__title-standing`}>{standingWords(s, stand.owed)}</span>
          </h2>
          <div className="page-head__actions">
            {edit && !voided && (
              <button type="button" className="btn" onClick={onEdit}>
                Edit
              </button>
            )}
            {onReceive && p.state === 'open' && (
              <button type="button" className="btn btn-main" onClick={onReceive}>
                Receive a slip
              </button>
            )}
          </div>
        </div>
      </header>
      {p.kind === 'receiver' && <p className="org-note">{RECEIVER_SENTENCE}</p>}
      {notes}

      <dl className="purchase__facts">
        {facts.map(([term, value, mono]) => (
          <div key={term}>
            <dt>{term}</dt>
            <dd className={mono && value !== '' ? 'org-mono' : undefined}>{value === '' ? <span className="purchase__none">Not given</span> : value}</dd>
          </div>
        ))}
      </dl>

      <div className="home__label">Lines</div>
      {p.lines.length === 0 ? <p className="home__muted">No lines yet.</p> : <Lines p={p} edit={edit && !voided} onLine={onLine} />}
      {edit && p.state === 'open' && (
        <div className="org-actions">
          <button type="button" className="btn" onClick={() => onLine('new')}>
            Add a line
          </button>
        </div>
      )}
      {lineForm}

      <div className="home__label">Slips and files</div>
      {p.slips.length > 0 && (
        <ul className="org-rows" data-testid="purchase-slips">
          {p.slips.map((slip) => (
            <li key={slip.id} className="org-row">
              <div className="org-row__main">
                <div>
                  <strong>{slip.number === '' ? 'Slip with no number' : `Slip ${slip.number}`}</strong>
                  {slip.voidedAt !== null && <span className="org-tag">void</span>}
                </div>
                <div className="org-sub">
                  {[
                    `Received ${dayWords(slip.receivedOn !== '' ? slip.receivedOn : isoDay(slip.createdAt))}`,
                    `${slip.units} ${slip.units === 1 ? 'item' : 'items'}`,
                    slip.shippedOn !== '' ? `shipped ${dayWords(slip.shippedOn)}` : '',
                    slip.carrier,
                  ]
                    .filter(Boolean)
                    .join(' · ')}
                </div>
              </div>
            </li>
          ))}
        </ul>
      )}
      {files}

      {edit && !voided && (
        <div className="org-actions purchase__turns">
          {p.state === 'open' ? (
            <button type="button" className="btn btn-quiet" disabled={busy} onClick={() => onTurn('close')}>
              Close this purchase
            </button>
          ) : (
            <button type="button" className="btn" disabled={busy} onClick={() => onTurn('reopen')}>
              Open it again
            </button>
          )}
          <button type="button" className="btn btn-danger" disabled={busy} onClick={() => onTurn('void')}>
            Void this purchase
          </button>
        </div>
      )}
      {edit && voided && p.contact !== '' && p.supplier !== null && (
        <div className="org-actions purchase__turns">
          <button type="button" className="btn" disabled={busy} onClick={onEmptyContact}>
            Empty the contact line
          </button>
        </div>
      )}
    </section>
  );
}

function Lines({ p, edit, onLine }: { p: Purchase; edit: boolean; onLine: (line: string) => void }) {
  const priced: FullPurchase | null = p.kind === 'full' ? p : null;
  const places = new Set(p.lines.map((l) => l.useAt).filter((x) => x !== ''));
  const lines: readonly ReceiverLine[] = p.lines;
  return (
    <table className="org-table purchase-table purchase-table--lines">
      <thead>
        <tr>
          <th>Line</th>
          <th>Part</th>
          <th>Condition</th>
          <th className="purchase__num">Ordered</th>
          <th className="purchase__num">Received</th>
          <th className="purchase__num">Owed</th>
          {priced && (
            <>
              <th className="purchase__num">Each</th>
              <th className="purchase__num">Total</th>
            </>
          )}
          {edit && <th aria-label="Change" />}
        </tr>
      </thead>
      <tbody>
        {lines.map((l, i) => {
          const price = priced ? (priced.lines[i] as PricedLine).price : null;
          const total = price && l.quantity !== null ? timesQuantity(price.amount, l.quantity) : null;
          const [first, ...rest] = [l.part, l.model, l.description].filter((x) => x !== '');
          return (
            <tr key={l.id} data-testid="purchase-line">
              <td className="org-mono purchase__l-number" data-label="Line">
                {l.number}
              </td>
              <td className="purchase__l-part">
                <strong>{first}</strong>
                {rest.map((x, n) => (
                  <div key={n} className="org-sub">
                    {x}
                  </div>
                ))}
                {places.size > 1 && l.useAt !== '' && <div className="org-sub">For {l.useAt}</div>}
                {l.note !== '' && <div className="org-sub purchase__note">{l.note}</div>}
              </td>
              <td className="purchase__l-condition" data-label="Condition">
                {CONDITION_WORDS[l.condition]}
              </td>
              <td className="purchase__num" data-label="Ordered">
                {l.quantity ?? 'Not said'}
              </td>
              <td className="purchase__num" data-label="Received">
                {l.received}
              </td>
              <td className="purchase__num" data-label="Owed">
                {l.owed === null ? '' : l.owed > 0 ? <span className="purchase__standing purchase__standing--owed">{l.owed}</span> : l.owed < 0 ? `${-l.owed} extra` : 0}
                {l.backorderDiffers && <div className="org-sub">Slip says {l.backorder} to come</div>}
              </td>
              {priced && (
                <>
                  <td className="purchase__num" data-label="Each">
                    {price ? moneyWords(price.amount, price.currency) : <span className="purchase__none">No price</span>}
                  </td>
                  <td className="purchase__num" data-label="Total">
                    {price && total !== null ? moneyWords(total, price.currency) : ''}
                  </td>
                </>
              )}
              {edit && (
                <td className="purchase__l-change">
                  <button type="button" className="btn btn-small btn-quiet" onClick={() => onLine(l.id)} aria-label={`Change line ${l.number || first}`}>
                    Change
                  </button>
                </td>
              )}
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}
