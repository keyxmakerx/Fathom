import { useEffect, useRef, useState } from 'react';

import { openElsewhere } from '../../api/estate';
import { fetchWarranties, type WarrantyItem, type WarrantyItemKind, type WarrantyPage } from '../../api/warranties';
import { coverageSentence } from '../inventory/EverywherePanel';
import { dayWords } from '../purchases/model';
import { EmptyState } from '../ui/EmptyState';
import { endsWords, soonWords, today } from './words';
import './warranty.css';

const KIND_WORD: Record<WarrantyItemKind, string> = { spare: 'Spare', device: 'Device', card: 'Card', power_supply: 'Power supply' };

/** A card and a power supply are often known only by their slot. */
export function warrantyTitle(item: Pick<WarrantyItem, 'kind' | 'name' | 'model'>): string {
  const slot = item.kind === 'power_supply' || (item.kind === 'card' && /^[\d/]+$/.test(item.name));
  if (slot && item.name !== '') return `${KIND_WORD[item.kind]} ${item.name}`;
  return item.name || item.model || KIND_WORD[item.kind];
}

/** The line under it: what it is and its model, neither said twice. */
function aboutWords(item: WarrantyItem): string {
  const title = warrantyTitle(item);
  return [title.startsWith(KIND_WORD[item.kind]) ? '' : KIND_WORD[item.kind], item.model === title ? '' : item.model].filter(Boolean).join(' · ');
}

/** Opens the thing where it is: a spare in its design's stock, the rest on their device. */
function open(item: WarrantyItem): void {
  openElsewhere(item.design, item.kind === 'spare' ? item.element : item.open);
}

export function WarrantyList({ page, on = today(), more, busy }: { page: WarrantyPage; on?: string; more?: () => void; busy?: boolean }) {
  return (
    <>
      {page.items.length === 0 ? (
        <EmptyState title="No warranties ending." compact>
          Items whose warranty ends within 90 days, or ended in the last 30, are listed here. Set the date on a spare's or a device's page.
        </EmptyState>
      ) : (
        <ul className="warranty-list">
          <li className="warranty-list__head" aria-hidden="true">
            <span>Item</span>
            <span>Where</span>
            <span>Design</span>
            <span>Warranty end</span>
          </li>
          {page.items.map((i) => (
            <li key={`${i.design}:${i.element}:${i.open}`} className="warranty-list__row" data-testid="warranty-row">
              <span className="warranty-list__item">
                <button type="button" className="btn-link" onClick={() => open(i)}>
                  {warrantyTitle(i)}
                </button>
                <span className="warranty-list__what">{aboutWords(i)}</span>
              </span>
              <span>{i.place}</span>
              <span>{i.designName ?? 'Unnamed design'}</span>
              <span className="warranty-list__end">
                <span>{dayWords(i.end)}</span>
                <span className={soonWords(i.end, on) ? 'warranty-soon' : 'warranty-list__what'}>{endsWords(i.end, on)}</span>
              </span>
            </li>
          ))}
        </ul>
      )}
      {page.next && more ? (
        <button type="button" className="btn-quiet" disabled={busy} onClick={more}>
          Show more
        </button>
      ) : null}
      {page.behind > 0 ? <p className="work__muted">{coverageSentence(page)}</p> : null}
    </>
  );
}

/** Home's Work tab (ADR-0110): read once on opening, not on a timer. */
export function WarrantiesSection({ organisationId }: { organisationId: string }) {
  const [page, setPage] = useState<WarrantyPage | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const asked = useRef(organisationId);

  const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
  useEffect(() => {
    asked.current = organisationId;
    setPage(null);
    setError(null);
    fetchWarranties(organisationId).then(
      (p) => asked.current === organisationId && setPage(p),
      (e: unknown) => asked.current === organisationId && setError(message(e)),
    );
  }, [organisationId]);

  const more = () => {
    if (!page?.next) return;
    setBusy(true);
    fetchWarranties(organisationId, page.next)
      .then(
        (p) => {
          if (asked.current !== organisationId) return;
          setPage({ ...p, items: [...page.items, ...p.items] });
          setError(null);
        },
        (e: unknown) => setError(message(e)),
      )
      .finally(() => setBusy(false));
  };

  return (
    <section className="work__section" aria-label="Warranties ending" data-testid="warranties">
      <h3 className="work__label">
        Warranties ending<span className="work__note"> · next 90 days and the last 30</span>
      </h3>
      {page ? <WarrantyList page={page} more={more} busy={busy} /> : error === null ? <p className="work__muted">Gathering the warranties…</p> : null}
      {error !== null ? <p className="work__muted">Could not gather the warranties: {error}</p> : null}
    </section>
  );
}
