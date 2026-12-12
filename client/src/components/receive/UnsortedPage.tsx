// Unsorted, in Inventory (ADR-0094 decision 10; VER-5): what was received on a phone, and what a
// Verify count found that Fathom did not know, waiting to be sorted. Anyone who can read sees what they
// took in; someone who can draw sees it all, ticks entries, and turns them into a device to place, a
// spare or a part (serials and photos filled in, ONE undo step), or discards them.

import { useEffect, useState } from 'react';

import { storeFile } from '../../api/files';
import { MAX_PER_DECISION, type EntryView } from '../../api/unsorted';
import type { Document } from '../../document/model';
import { findNode, readDeviceFields } from '../../document/model';
import { listStock } from '../../document/stock';
import { imageDataUrl } from '../docs/sniff';
import { scopeLabel, type CountScope } from '../verify/classify';
import { isRefused } from '../verify/useCounts';
import { PageHeader } from '../ui/PageHeader';
import { orderLabel } from './receiveOrder';
import { SortPanel, sortWords, type SortChoice } from './SortPanel';
import { sortInto } from './sort';
import type { UnsortedStore } from './useUnsorted';
import './receive.css';

const when = (ms: number): string => new Date(ms).toLocaleString('en-GB', { day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit' });
const plural = (n: number, one: string, many = `${one}s`): string => `${n} ${n === 1 ? one : many}`;

/** What a person calls the place an entry was received in. */
export function placeLabel(doc: Document, place: string | null): string | null {
  if (place === null) return null;
  const kind = place.slice(0, place.indexOf(':'));
  const scope: CountScope | null =
    kind === 'rack' ? { kind: 'rack', id: place } : kind === 'store' ? { kind: 'store', id: place } : kind === 'premises' ? { kind: 'site', id: place } : null;
  return scope ? scopeLabel(doc, scope) : 'a room';
}

/** What a sorted entry became, in words, while it is still in the design. */
export function becameLabel(doc: Document, node: string | null): string | null {
  if (node === null) return null;
  const n = findNode(doc, node);
  if (!n || n.absentSince !== undefined) return 'something since removed';
  if (node.startsWith('device:')) return readDeviceFields(n).hostname ?? 'a device';
  const item = listStock(doc).find((i) => i.id === node);
  return item ? (item.name ?? item.model ?? item.serial ?? 'a spare') : 'a spare';
}

function Thumb({ store, entry }: { store: Pick<UnsortedStore, 'photo'>; entry: EntryView }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    if (entry.photos === 0) return undefined;
    let live = true;
    void store.photo(entry, 1).then((b) => {
      if (live && !isRefused(b)) setUrl(imageDataUrl(b));
    });
    return () => {
      live = false;
    };
    // Read again only when the entry gains its first photo.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [entry.id, entry.photos > 0]);
  if (entry.photos === 0) return <span className="unsorted-item__nophoto">No photo</span>;
  return url ? <img className="unsorted-item__photo" src={url} alt={`Photo of ${entry.read || 'a box with no label'}`} /> : <span className="unsorted-item__nophoto">Loading…</span>;
}

export interface UnsortedPageProps {
  store: UnsortedStore;
  doc: Document;
  getDoc(): Document | null;
  canDraw: boolean;
  accountId: string;
  actor?: string;
  organisationId: string;
  designId: string;
  premisesId: string | null;
  /** Writes an edit as one undo step and resolves once it is saved. */
  apply(next: Document): Promise<{ refused: string } | void>;
  /** Opens Receive, with the Where bar's place if it names one. Absent: no Receive button. */
  onReceive?(): void;
  /** What Receive will say it is receiving into, for the button. */
  receiveInto?: string | null;
}

export function UnsortedPage(props: UnsortedPageProps) {
  const { store, doc, canDraw, accountId, onReceive, receiveInto } = props;
  const waiting = store.list.filter((e) => e.state === 'waiting');
  const decided = store.list
    .filter((e) => e.state !== 'waiting')
    .sort((a, b) => (b.decidedAt ?? 0) - (a.decidedAt ?? 0))
    .slice(0, 20);
  const [ticked, setTicked] = useState<ReadonlySet<string>>(new Set());
  const [sorting, setSorting] = useState(false);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<{ text: string; bad: boolean } | null>(null);

  const chosen = waiting.filter((e) => ticked.has(e.id));
  const toggle = (id: string) =>
    setTicked((t) => {
      const next = new Set(t);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const discard = async () => {
    setBusy(true);
    setSaid(null);
    const done = await store.discard(chosen);
    setBusy(false);
    setConfirmDiscard(false);
    if (isRefused(done)) {
      setSaid({ text: done.refused, bad: true });
      return;
    }
    setTicked(new Set());
    setSaid({ text: `${plural(done.length, 'entry', 'entries')} discarded. What was read and the photos were removed.`, bad: false });
  };

  const sort = async (choice: SortChoice) => {
    setBusy(true);
    setSaid(null);
    const rows = chosen.map((entry) => ({ entry, kind: choice.kinds.get(entry.id) ?? ('spare' as const), serial: choice.serials.get(entry.id) ?? entry.read }));
    const out = await sortInto(
      {
        store,
        getDoc: props.getDoc,
        premisesId: props.premisesId,
        ...(props.actor ? { actor: props.actor } : {}),
        storeFile: (bytes) => storeFile(props.organisationId, props.designId, bytes),
        apply: props.apply,
      },
      choice.targets,
      rows,
    );
    setBusy(false);
    if (!out.ok) {
      setSaid({ text: out.message, bad: true });
      return;
    }
    setSorting(false);
    setTicked(new Set());
    const did = sortWords(rows.map((r) => r.kind)).replace(/^Make/, 'Made').replace(/^Add/, 'Added').replace(/ and add /, ' and added ');
    setSaid({ text: `${did}, with serials and photos. One Undo takes them all back.`, bad: false });
  };

  const meta = (e: EntryView): string => {
    const where = placeLabel(doc, e.place);
    const who = e.addedBy === accountId ? 'you' : e.addedByName;
    const from = e.countId !== null ? `Not in Fathom in a count, read by ${e.scannedByName ?? 'someone'}` : `Received by ${who}`;
    const order = orderLabel(doc, e.order);
    return [
      `${from} · ${when(e.createdAt)}`,
      order ? `for the order of ${order}` : null,
      where ? `in ${where}` : null,
      e.photos > 0 ? plural(e.photos, 'photo') : null,
      e.note ? `“${e.note}”` : null,
    ]
      .filter((x) => x !== null)
      .join(' · ');
  };

  return (
    <section className="inv-corr inv-corr--page unsorted-page" aria-label="Unsorted">
      <PageHeader
        title={`Unsorted (${waiting.length} waiting)`}
        actions={
          onReceive ? (
            <button type="button" className="btn btn-main" onClick={onReceive}>
              {receiveInto ? `Receive into ${receiveInto}` : 'Receive'}
            </button>
          ) : null
        }
        lede={`Things received on a phone, and what a count found that Fathom did not know. ${canDraw ? 'Tick some to turn into a device, a spare or a part.' : 'Someone who can draw sorts them.'}`}
        testId="unsorted-head"
      />
      <div className="unsorted-page__toolbar">
        {canDraw && waiting.length > 0 ? (
          <>
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={() => setTicked(ticked.size === waiting.length ? new Set() : new Set(waiting.slice(0, MAX_PER_DECISION).map((e) => e.id)))}
            >
              {ticked.size === waiting.length ? 'Untick all' : 'Tick all'}
            </button>
            <button type="button" className="btn btn-main" disabled={busy || chosen.length === 0 || chosen.length > MAX_PER_DECISION} onClick={() => setSorting(true)}>
              Sort ticked ({chosen.length})
            </button>
            {confirmDiscard ? (
              <>
                <span className="inv-page__muted">Discard {plural(chosen.length, 'entry', 'entries')} and remove what was read?</span>
                <button type="button" className="btn btn-danger" disabled={busy} onClick={() => void discard()}>
                  Yes, discard
                </button>
                <button type="button" className="btn" onClick={() => setConfirmDiscard(false)}>
                  Cancel
                </button>
              </>
            ) : (
              <button type="button" className="btn" disabled={busy || chosen.length === 0} onClick={() => setConfirmDiscard(true)}>
                Discard ticked
              </button>
            )}
          </>
        ) : null}
      </div>
      {said ? (
        <p className={said.bad ? 'inv-corr__refused' : 'inv-page__muted'} role={said.bad ? 'alert' : 'status'} data-testid="unsorted-said">
          {said.text}
        </p>
      ) : null}
      {sorting && chosen.length > 0 ? (
        <SortPanel doc={doc} entries={chosen} busy={busy} onSort={(c) => void sort(c)} onCancel={() => setSorting(false)} />
      ) : null}
      {waiting.length === 0 ? <p className="inv-page__muted">Nothing is waiting.{onReceive ? ' Receive boxes on a phone, and sort them here later.' : ''}</p> : null}
      <ul className="unsorted-list" data-testid="unsorted-list">
        {waiting.map((e) => (
          <li key={e.id} className={`unsorted-item${ticked.has(e.id) ? ' unsorted-item--ticked' : ''}`}>
            {canDraw ? <input type="checkbox" checked={ticked.has(e.id)} disabled={busy} onChange={() => toggle(e.id)} aria-label={`Choose ${e.read || 'the box with no label'}`} /> : <span />}
            <Thumb store={store} entry={e} />
            <span className="unsorted-item__body">
              <span className="unsorted-item__read">{e.read || 'No label'}</span>
              <span className="unsorted-item__meta">{meta(e)}</span>
            </span>
          </li>
        ))}
      </ul>
      {decided.length > 0 ? (
        <>
          <h3 className="inv-path__head">Sorted lately</h3>
          <ul className="inv-corr__waiting">
            {decided.map((e) => (
              <li key={e.id}>
                <span className="unsorted-item__read">{e.read || (e.state === 'discarded' ? '(removed)' : 'No label')}</span>{' '}
                <span className="inv-page__muted">
                  {e.state === 'sorted' ? `became ${becameLabel(doc, e.became)}` : 'discarded'} · {when(e.decidedAt ?? e.createdAt)}
                </span>
              </li>
            ))}
          </ul>
        </>
      ) : null}
    </section>
  );
}
