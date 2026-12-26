// What ticked Unsorted entries become (ADR-0094 decision 10; VER-5): each one a device to place, a spare
// (a whole device on the shelf) or a part, with its serial filled in from what was read. "All become"
// sets every row at once; a row can be changed on its own, so three boxes can become one device and two
// spares in ONE step. Many of the same model share the model field. Presentational: the page sorts.

import { useId, useState } from 'react';

import type { EntryView } from '../../api/unsorted';
import type { Document } from '../../document/model';
import { itemTitle, listStores, PART_LABEL, STATE_LABEL, type StockItemView } from '../../document/stock';
import { assignOrdered, orderMatches } from './placing';
import { orderLabel, orderStoreId } from './receiveOrder';
import type { SortKind, SortTargets } from './sortPlan';
import { plural } from '../../util/words.ts';

const PARTS = ['card', 'optic', 'power_supply', 'cable', 'other'] as const;
type PartKind = (typeof PARTS)[number];
const KINDS = ['device', 'spare', 'part'] as const;

export const KIND_WORDS: Record<SortKind, { label: string; hint: string }> = {
  device: { label: 'Device to place', hint: 'Stands on the canvas in no rack until someone places it. Pick its model when you place it.' },
  spare: { label: 'Spare', hint: 'A whole device kept on the shelf.' },
  part: { label: 'Part', hint: 'A card, optic, power supply, lead or other part kept as a spare.' },
};

export interface SortChoice {
  targets: SortTargets;
  kinds: ReadonlyMap<string, SortKind>;
  serials: ReadonlyMap<string, string>;
  /** For the rows the person said are something drawn as coming: row id to the drawn item. */
  ordered: ReadonlyMap<string, string>;
}

/** One row to sort: an Unsorted entry, or a unit from a purchase. */
export interface SortEntry extends Pick<EntryView, 'id' | 'read' | 'photos' | 'order'> {
  purchase?: { model: string; part: string };
}

export interface SortPanelProps {
  doc: Document;
  entries: readonly SortEntry[];
  busy: boolean;
  onSort(choice: SortChoice): void;
  onCancel(): void;
}

const nameOf = (e: SortEntry): string => (e.purchase ? e.purchase.model || e.purchase.part || 'an item from a purchase' : e.read || 'the box with no label');
const hasModel = (e: SortEntry): boolean => e.purchase !== undefined && (e.purchase.model !== '' || e.purchase.part !== '');

/** What a drawn item on order says, so the person can tell whether it is the one in front of them. */
function drawnWords(doc: Document, item: StockItemView): string {
  const store = listStores(doc).find((s) => s.id === item.storeId)?.name;
  return [
    `${item.count > 1 ? `${item.count} × ` : ''}${itemTitle(item)}`,
    STATE_LABEL[item.state].toLowerCase(),
    item.due ? `due ${item.due}` : null,
    item.serial ? `serial ${item.serial}` : null,
    store || item.bin ? `for ${[store, item.bin].filter(Boolean).join(' · ')}` : null,
    item.note ? `“${item.note}”` : null,
  ]
    .filter(Boolean)
    .join(', ');
}

/** "Make 1 device and add 2 spares": what the button does, in the order they are made. */
export function sortWords(kinds: Iterable<SortKind>): string {
  const n = { device: 0, spare: 0, part: 0 };
  for (const k of kinds) n[k]++;
  const parts = [
    n.device > 0 ? `make ${plural(n.device, 'device')}` : null,
    n.spare + n.part > 0 ? `add ${[n.spare > 0 ? plural(n.spare, 'spare') : null, n.part > 0 ? plural(n.part, 'part') : null].filter(Boolean).join(' and ')}` : null,
  ].filter(Boolean) as string[];
  const s = parts.join(' and ');
  return s.charAt(0).toUpperCase() + s.slice(1);
}

export function SortPanel({ doc, entries, busy, onSort, onCancel }: SortPanelProps) {
  const id = useId();
  const [all, setAll] = useState<SortKind | null>('spare');
  const [kinds, setKinds] = useState<ReadonlyMap<string, SortKind>>(() => new Map(entries.map((e) => [e.id, 'spare' as SortKind])));
  const [name, setName] = useState('');
  const [spareModel, setSpareModel] = useState('');
  const [partModel, setPartModel] = useState('');
  const [part, setPart] = useState<PartKind>('optic');
  const stores = listStores(doc);
  // Boxes from an order start in the order's store.
  const [storeId, setStoreId] = useState<string>(() => orderStoreId(doc, entries.map((e) => e.order)) ?? stores[0]?.id ?? '');
  const [bin, setBin] = useState('');
  const [serials, setSerials] = useState<ReadonlyMap<string, string>>(() => new Map(entries.map((e) => [e.id, e.read])));
  const [answers, setAnswers] = useState<ReadonlyMap<string, boolean>>(() => new Map());
  const n = entries.length;
  const bought = entries.filter((e) => e.purchase);
  const matches = orderMatches(
    doc,
    bought.map((e) => ({ id: e.id, model: e.purchase!.model, part: e.purchase!.part, serial: serials.get(e.id) ?? e.read, device: (kinds.get(e.id) ?? 'spare') === 'device' })),
  );
  const unanswered = matches.filter((m) => !answers.has(m.item.id)).length;
  const used = new Set(entries.map((e) => kinds.get(e.id) ?? 'spare'));
  const devices = entries.filter((e) => kinds.get(e.id) === 'device').length;
  // A box from an order or a purchase takes its model, so those fields show only for boxes without one.
  const typed = (k: SortKind) => entries.some((e) => (kinds.get(e.id) ?? 'spare') === k && orderLabel(doc, e.order) === null && !hasModel(e));

  // What sort of part is asked for every part no order says it of: a purchase names a model only.
  const askPart = entries.some((e) => kinds.get(e.id) === 'part' && orderLabel(doc, e.order) === null);

  const setEvery = (k: SortKind) => {
    setAll(k);
    setKinds(new Map(entries.map((e) => [e.id, k])));
  };
  const setOne = (entryId: string, k: SortKind) => {
    const next = new Map(kinds).set(entryId, k);
    setKinds(next);
    const values = new Set(next.values());
    setAll(values.size === 1 ? k : null);
  };

  const choice = (): SortChoice => ({
    targets: { device: { name }, spare: { model: spareModel }, part: { part, model: partModel }, storeId: storeId || null, bin },
    kinds,
    serials,
    ordered: assignOrdered(matches, new Set([...answers].filter(([, yes]) => yes).map(([id]) => id))),
  });

  return (
    <form
      className="unsorted-sort"
      aria-label="Sort into the design"
      data-testid="unsorted-sort"
      onSubmit={(e) => {
        e.preventDefault();
        onSort(choice());
      }}
    >
      <fieldset className="unsorted-sort__kinds">
        <legend>{n === 1 ? 'It becomes' : `All ${n} become`}</legend>
        {KINDS.map((k) => (
          <label key={k} title={KIND_WORDS[k].hint}>
            <input type="radio" name={`${id}-kind`} value={k} checked={all === k} onChange={() => setEvery(k)} />
            {KIND_WORDS[k].label}
          </label>
        ))}
      </fieldset>
      {all !== null ? <p className="inv-page__muted">{KIND_WORDS[all].hint}</p> : <p className="inv-page__muted">A mix: each row says what it becomes.</p>}
      <div className="unsorted-sort__fields">
        {used.has('device') ? (
          <label className="unsorted-sort__field">
            {devices === 1 ? 'Device name' : `Device name (numbered 1 to ${devices})`}
            <input value={name} onChange={(e) => setName(e.target.value)} required maxLength={63} placeholder="edge-sw" />
          </label>
        ) : null}
        {typed('spare') ? (
          <label className="unsorted-sort__field">
            Spare's model
            <input value={spareModel} onChange={(e) => setSpareModel(e.target.value)} maxLength={120} placeholder="EX2300-24P" />
          </label>
        ) : null}
        {askPart ? (
          <label className="unsorted-sort__field">
            What part
            <select value={part} onChange={(e) => setPart(e.target.value as PartKind)}>
              {PARTS.map((p) => (
                <option key={p} value={p}>
                  {PART_LABEL[p]}
                </option>
              ))}
            </select>
          </label>
        ) : null}
        {typed('part') ? (
          <label className="unsorted-sort__field">
            Part's model
            <input value={partModel} onChange={(e) => setPartModel(e.target.value)} maxLength={120} placeholder="SFP-10G-LR" />
          </label>
        ) : null}
        {used.has('spare') || used.has('part') ? (
          <>
            <label className="unsorted-sort__field">
              Store
              <select value={storeId} onChange={(e) => setStoreId(e.target.value)}>
                <option value="">No store yet</option>
                {stores.map((s) => (
                  <option key={s.id} value={s.id}>
                    {s.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="unsorted-sort__field">
              Bin
              <input value={bin} onChange={(e) => setBin(e.target.value)} maxLength={120} placeholder="Shelf 2" />
            </label>
          </>
        ) : null}
      </div>
      {matches.map((m) => {
        const some = Math.min(m.item.count, m.rows.length);
        return (
          <fieldset key={m.item.id} className="unsorted-sort__kinds unsorted-sort__ordered" data-testid="sort-ordered">
            <legend>Is this what was on order?</legend>
            <p>
              The design already shows <b>{drawnWords(doc, m.item)}</b>.
            </p>
            {([true, false] as const).map((yes) => (
              <label key={String(yes)}>
                <input type="radio" name={`${id}-ordered-${m.item.id}`} checked={answers.get(m.item.id) === yes} onChange={() => setAnswers((a) => new Map(a).set(m.item.id, yes))} />
                {yes ? (some === 1 ? 'Yes, this is that one' : `Yes, ${some} of these are those`) : some === 1 ? 'No, it is another one' : 'No, they are others'}
              </label>
            ))}
            <p className="inv-page__muted">Yes ends it as on order and keeps its place and note. No leaves it on order.</p>
          </fieldset>
        );
      })}
      <div>
        <p className="inv-page__muted">{bought.length === 0 ? 'Serials, from what was read.' : bought.length === n ? 'Serials, from the slip.' : 'Serials, from the slip and from what was read.'} Change any that are wrong.</p>
        <ul className="unsorted-sort__serials">
          {entries.map((e) => (
            <li key={e.id}>
              <span className="inv-page__muted">
                {e.purchase ? `${nameOf(e)} · from a purchase` : e.read || 'No label'}
                {e.photos > 0 ? ` · ${plural(e.photos, 'photo')}` : ''}
                {orderLabel(doc, e.order) ? ` · arrives off the order of ${orderLabel(doc, e.order)}` : ''}
              </span>
              <span className="unsorted-sort__row">
                <input
                  value={serials.get(e.id) ?? ''}
                  aria-label={`Serial for ${e.purchase ? [nameOf(e), e.read].filter(Boolean).join(' ') : nameOf(e)}`}
                  placeholder={e.purchase ? 'No serial' : undefined}
                  autoCapitalize="characters"
                  spellCheck={false}
                  onChange={(ev) => setSerials((m) => new Map(m).set(e.id, ev.target.value))}
                />
                {n > 1 ? (
                  <select value={kinds.get(e.id) ?? 'spare'} aria-label={`What ${e.purchase ? [nameOf(e), e.read].filter(Boolean).join(' ') : nameOf(e)} becomes`} onChange={(ev) => setOne(e.id, ev.target.value as SortKind)}>
                    {KINDS.map((k) => (
                      <option key={k} value={k}>
                        {KIND_WORDS[k].label}
                      </option>
                    ))}
                  </select>
                ) : null}
              </span>
            </li>
          ))}
        </ul>
      </div>
      {unanswered > 0 ? <p className="inv-page__muted">Say whether it is what was on order before going on.</p> : null}
      <div className="unsorted-sort__actions">
        <button type="submit" className="btn btn-main" disabled={busy || unanswered > 0 || (used.has('device') && name.trim() === '')}>
          {busy ? 'Sorting…' : sortWords(entries.map((e) => kinds.get(e.id) ?? 'spare'))}
        </button>
        <button type="button" className="btn" onClick={onCancel} disabled={busy}>
          Cancel
        </button>
      </div>
    </form>
  );
}
