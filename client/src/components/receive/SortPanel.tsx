// What ticked Unsorted entries become (ADR-0094 decision 10; VER-5): a device to place, a spare (a whole
// device on the shelf) or a part, then one serial per entry, filled in from what was read. Many of the
// same model are one step. Presentational: the page does the sorting.

import { useId, useState } from 'react';

import type { EntryView } from '../../api/unsorted';
import type { Document } from '../../document/model';
import { listStores, PART_LABEL } from '../../document/stock';
import type { SortKind, SortTarget } from './sortPlan';

const PARTS = ['card', 'optic', 'power_supply', 'cable', 'other'] as const;
type PartKind = (typeof PARTS)[number];

const KIND_WORDS: Record<SortKind, { label: string; hint: string }> = {
  device: { label: 'Device to place', hint: 'Stands on the canvas in no rack until someone places it.' },
  spare: { label: 'Spare', hint: 'A whole device kept on the shelf.' },
  part: { label: 'Part', hint: 'A card, optic, power supply, lead or other part kept as a spare.' },
};

export interface SortPanelProps {
  doc: Document;
  entries: readonly EntryView[];
  busy: boolean;
  onSort(target: SortTarget, serials: ReadonlyMap<string, string>): void;
  onCancel(): void;
}

export function SortPanel({ doc, entries, busy, onSort, onCancel }: SortPanelProps) {
  const id = useId();
  const [kind, setKind] = useState<SortKind>('spare');
  const [name, setName] = useState('');
  const [model, setModel] = useState('');
  const [part, setPart] = useState<PartKind>('optic');
  const stores = listStores(doc);
  const [storeId, setStoreId] = useState<string>(stores[0]?.id ?? '');
  const [bin, setBin] = useState('');
  const [serials, setSerials] = useState<ReadonlyMap<string, string>>(() => new Map(entries.map((e) => [e.id, e.read])));
  const n = entries.length;

  const target = (): SortTarget =>
    kind === 'device'
      ? { kind: 'device', name }
      : kind === 'spare'
        ? { kind: 'spare', model, storeId: storeId || null, bin }
        : { kind: 'part', part, model, storeId: storeId || null, bin };

  const go =
    kind === 'device' ? `Make ${n === 1 ? 'the device' : `${n} devices`}` : kind === 'spare' ? `Add ${n === 1 ? 'the spare' : `${n} spares`}` : `Add ${n === 1 ? 'the part' : `${n} parts`}`;

  return (
    <form
      className="unsorted-sort"
      aria-label="Sort into the design"
      data-testid="unsorted-sort"
      onSubmit={(e) => {
        e.preventDefault();
        onSort(target(), serials);
      }}
    >
      <fieldset className="unsorted-sort__kinds">
        <legend>
          {n === 1 ? 'It becomes' : `These ${n} become`}
        </legend>
        {(['device', 'spare', 'part'] as const).map((k) => (
          <label key={k} title={KIND_WORDS[k].hint}>
            <input type="radio" name={`${id}-kind`} value={k} checked={kind === k} onChange={() => setKind(k)} />
            {KIND_WORDS[k].label}
          </label>
        ))}
      </fieldset>
      <p className="inv-page__muted">{KIND_WORDS[kind].hint}{kind === 'device' ? ' Pick its model when you place it.' : ''}</p>
      <div className="unsorted-sort__fields">
        {kind === 'device' ? (
          <label className="unsorted-sort__field">
            {n === 1 ? 'Name' : `Name (numbered 1 to ${n})`}
            <input value={name} onChange={(e) => setName(e.target.value)} required maxLength={63} placeholder="edge-sw" />
          </label>
        ) : (
          <>
            {kind === 'part' ? (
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
            <label className="unsorted-sort__field">
              Model{n > 1 ? ' (all of them)' : ''}
              <input value={model} onChange={(e) => setModel(e.target.value)} maxLength={120} placeholder={kind === 'part' ? 'SFP-10G-LR' : 'EX2300-24P'} />
            </label>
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
        )}
      </div>
      <div>
        <p className="inv-page__muted">Serials, from what was read. Change any that are wrong.</p>
        <ul className="unsorted-sort__serials">
          {entries.map((e) => (
            <li key={e.id}>
              <span className="inv-page__muted">
                {e.read || 'No label'}
                {e.photos > 0 ? ` · ${e.photos === 1 ? '1 photo' : `${e.photos} photos`}` : ''}
              </span>
              <input
                value={serials.get(e.id) ?? ''}
                aria-label={`Serial for ${e.read || 'the box with no label'}`}
                autoCapitalize="characters"
                spellCheck={false}
                onChange={(ev) => setSerials((m) => new Map(m).set(e.id, ev.target.value))}
              />
            </li>
          ))}
        </ul>
      </div>
      <div className="unsorted-sort__actions">
        <button type="submit" className="unsorted-page__go" disabled={busy || (kind === 'device' && name.trim() === '')}>
          {busy ? 'Sorting…' : go}
        </button>
        <button type="button" onClick={onCancel} disabled={busy}>
          Cancel
        </button>
      </div>
    </form>
  );
}
