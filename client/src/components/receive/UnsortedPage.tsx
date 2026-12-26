// Unsorted, in Inventory (ADR-0094 decision 10; VER-5): what was received on a phone, and what a
// Verify count found that Fathom did not know, waiting to be sorted. Anyone who can read sees what they
// took in; someone who can draw sees it all, ticks entries, and turns them into a device to place, a
// spare or a part (serials and photos filled in, ONE undo step), or discards them.
//
// Items sent from a purchase (ADR-0111 decision 7.5) are listed with them, marked "From a purchase",
// and sorted by the same panel. They are placed by claiming their ids from the server, never marked
// sorted by this browser. The same panel also holds the units a person chose on a slip and asked to
// put into this design.

import { useEffect, useMemo, useRef, useState } from 'react';

import { storeFile } from '../../api/files';
import { claimUnits, refusalSentence, releaseClaims, type Offer } from '../../api/placing';
import { PurchaseConflict } from '../../api/purchases';
import { MAX_PER_DECISION, type EntryView } from '../../api/unsorted';
import type { Document } from '../../document/model';
import { findNode, readDeviceFields } from '../../document/model';
import { listStock } from '../../document/stock';
import type { RefusedReport } from '../design/liveSession';
import { imageDataUrl } from '../docs/sniff';
import type { PlaceRequest } from '../purchases/placeRequest';
import { scopeLabel, type CountScope } from '../verify/classify';
import { isRefused } from '../verify/useCounts';
import { PageHeader } from '../ui/PageHeader';
import { ClaimHold, type PlaceRow } from './placing';
import { orderLabel } from './receiveOrder';
import { SortPanel, sortWords, type SortChoice, type SortEntry } from './SortPanel';
import { sortInto } from './sort';
import type { SortKind } from './sortPlan';
import type { OfferStore } from './useOffers';
import type { UnsortedStore } from './useUnsorted';
import './receive.css';
import { plural } from '../../util/words.ts';

const when = (ms: number): string => new Date(ms).toLocaleString('en-GB', { day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit' });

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

export const offerName = (o: Pick<Offer, 'model' | 'part'>): string => o.model || o.part || 'Item with no model';

/** Offered to whoever draws there, and free to take now. */
const takeable = (o: Offer): boolean => !o.stale && !(o.claimed && !o.claimMine);

const offerRow = (o: Offer): PlaceRow => ({ from: 'entry', id: o.entry, serial: o.serial, model: o.model, part: o.part, condition: null });

const rowName = (r: PlaceRow): string => [r.model || r.part || 'an item', r.serial].filter(Boolean).join(' ');

/** What the sort panel is holding. */
interface Open {
  entries: readonly EntryView[];
  units: readonly PlaceRow[];
  /** The purchase to go back to, when the units were chosen on a slip. */
  purchase: string | null;
}

export interface UnsortedPageProps {
  store: UnsortedStore;
  /** Items from purchases. Absent: none are shown. */
  offers?: OfferStore;
  doc: Document;
  getDoc(): Document | null;
  canDraw: boolean;
  accountId: string;
  actor?: string;
  organisationId: string;
  designId: string;
  premisesId: string | null;
  /** Writes an edit as one undo step and resolves once it is saved. */
  apply(next: Document, onRefused?: (report: RefusedReport) => void): Promise<{ refused: string } | void>;
  /** The hardware catalogue, for what a unit from a purchase is. */
  catalogue?: readonly { model: string }[];
  /** Opens Receive, with the Where bar's place if it names one. Absent: no Receive button. */
  onReceive?(): void;
  /** What Receive will say it is receiving into, for the button. */
  receiveInto?: string | null;
  /** Units chosen on a slip to put into this design, until the panel holding them closes. */
  request?: PlaceRequest | null;
  onRequestDone?(): void;
  onOpenPurchase?(purchase: string): void;
}

export function UnsortedPage(props: UnsortedPageProps) {
  const { store, offers, doc, canDraw, accountId, onReceive, receiveInto, organisationId, designId, request, onRequestDone, onOpenPurchase } = props;
  const waiting = store.list.filter((e) => e.state === 'waiting');
  const offered = offers?.list ?? [];
  const total = waiting.length + offered.length;
  const decided = store.list
    .filter((e) => e.state !== 'waiting')
    .sort((a, b) => (b.decidedAt ?? 0) - (a.decidedAt ?? 0))
    .slice(0, 20);
  const [ticked, setTicked] = useState<ReadonlySet<string>>(new Set());
  const [open, setOpen] = useState<Open | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<{ text: string; bad: boolean; purchase?: string | null } | null>(null);

  const hold = useMemo(
    () =>
      new ClaimHold(
        designId,
        { claim: (items) => claimUnits(organisationId, designId, items), release: (nodes) => releaseClaims(organisationId, designId, nodes) },
        typeof sessionStorage === 'undefined' ? null : sessionStorage,
      ),
    [organisationId, designId],
  );
  // Which opening of the panel is current: a claim that answers after it was closed is let go.
  const turn = useRef(0);
  useEffect(
    () => () => {
      turn.current += 1;
      void hold.release().catch(() => undefined);
    },
    [hold],
  );

  const chosen = waiting.filter((e) => ticked.has(e.id));
  const chosenOffers = offered.filter((o) => ticked.has(o.entry));
  const count = chosen.length + chosenOffers.length;
  const stuck = chosenOffers.filter((o) => !takeable(o));
  const ids = [...waiting.map((e) => e.id), ...offered.map((o) => o.entry)];
  const toggle = (id: string) =>
    setTicked((t) => {
      const next = new Set(t);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  /** Claims the units, leaving out any that cannot be had, then opens the panel on what is left. */
  async function openOn(entries: readonly EntryView[], units: readonly PlaceRow[], purchase: string | null) {
    const mine = ++turn.current;
    setBusy(true);
    setSaid(null);
    let left = units;
    const refused: string[] = [];
    try {
      await hold.releaseLeftOver().catch(() => undefined);
      while (left.length > 0) {
        try {
          await hold.ensure(left.map((u) => ({ from: u.from, id: u.id, kind: 'stock-item' })));
          break;
        } catch (e) {
          const no = e instanceof PurchaseConflict && e.conflict.kind === 'refused' ? e.conflict.units : null;
          if (no === null || !left.some((u) => no.some((n) => n.id === u.id))) throw e;
          refused.push(...left.flatMap((u) => no.filter((n) => n.id === u.id).map((n) => `${rowName(u)} (${n.why})`)));
          left = left.filter((u) => !no.some((n) => n.id === u.id));
        }
      }
    } catch (e) {
      if (turn.current !== mine) return;
      setBusy(false);
      setSaid({ text: refusalSentence(e), bad: true, purchase });
      return;
    }
    if (turn.current !== mine) {
      void hold.release(left.map((u) => u.id)).catch(() => undefined);
      return;
    }
    setBusy(false);
    if (refused.length > 0) setSaid({ text: `Cannot be put in now: ${refused.join('; ')}.`, bad: true, purchase });
    if (entries.length + left.length > 0) setOpen({ entries, units: left, purchase });
    else if (purchase !== null) onRequestDone?.();
    void offers?.refresh();
  }

  const asked = canDraw ? (request ?? null) : null;
  useEffect(() => {
    if (asked !== null) void openOn([], asked.units, asked.purchase);
    return () => {
      turn.current += 1;
      void hold.release().catch(() => undefined);
    };
    // One opening for each request; what `openOn` reads besides is stable for this design.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [asked, hold]);

  const close = () => {
    turn.current += 1;
    setOpen(null);
    void hold.release().catch(() => undefined);
    if (request) onRequestDone?.();
    void offers?.refresh();
  };

  const discard = async () => {
    setBusy(true);
    setSaid(null);
    let gone = 0;
    let refused: string | null = null;
    if (chosen.length > 0) {
      const done = await store.discard(chosen);
      if (isRefused(done)) refused = done.refused;
      else gone += done.length;
    }
    if (refused === null && chosenOffers.length > 0 && offers) {
      const done = await offers.discard(chosenOffers.map((o) => o.entry));
      gone += done.done;
      if ('refused' in done) refused = done.refused;
    }
    setBusy(false);
    setConfirmDiscard(false);
    if (refused !== null) {
      setSaid({ text: refused, bad: true });
      return;
    }
    setTicked(new Set());
    const back = chosenOffers.length > 0 ? ' What came from a purchase waits on it again.' : '';
    setSaid({ text: `${plural(gone, 'entry', 'entries')} discarded.${chosen.length > 0 ? ' What was read and the photos were removed.' : ''}${back}`, bad: false });
  };

  const sort = async (choice: SortChoice) => {
    if (!open) return;
    setBusy(true);
    setSaid(null);
    const kindOf = (id: string): SortKind => choice.kinds.get(id) ?? 'spare';
    const rows = open.entries.map((entry) => ({ entry, kind: kindOf(entry.id), serial: choice.serials.get(entry.id) ?? entry.read }));
    // The button waits until every unit has an answer.
    const units = open.units.map((row) => {
      const sort = choice.sorts.get(row.id);
      return { row, kind: choice.kinds.get(row.id)!, ...(sort ? { sort } : {}), serial: choice.serials.get(row.id) ?? row.serial, ordered: choice.ordered.get(row.id) ?? null };
    });
    const out = await sortInto(
      {
        store,
        getDoc: props.getDoc,
        premisesId: props.premisesId,
        ...(props.actor ? { actor: props.actor } : {}),
        storeFile: (bytes) => storeFile(organisationId, designId, bytes),
        apply: props.apply,
      },
      choice.targets,
      rows,
      units.length > 0 ? { hold, rows: units } : undefined,
    );
    setBusy(false);
    void offers?.refresh();
    if (!out.ok) {
      setSaid({ text: out.message, bad: true, purchase: open.purchase });
      return;
    }
    const leftOut = out.leftOut ?? [];
    const all = rows.length + units.length;
    const kinds = [...rows.map((r) => r.kind), ...units.filter((u) => !leftOut.some((l) => l.id === u.row.id)).map((u) => u.kind)];
    const did = kinds.length === 0 ? '' : sortWords(kinds).replace(/^Make/, 'Made').replace(/^Add/, 'Added').replace(/ and add /, ' and added ');
    const purchase = open.purchase;
    setOpen(null);
    setTicked(new Set());
    if (purchase !== null) onRequestDone?.();
    if (leftOut.length === 0) {
      setSaid({ text: `${did}, with serials${rows.length > 0 ? ' and photos' : ''}. One Undo takes them all back.`, bad: false, purchase });
      return;
    }
    const missed = leftOut.map((l) => `${rowName(units.find((u) => u.row.id === l.id)!.row)} (${l.why})`).join('; ');
    setSaid({
      text: `Only ${all - leftOut.length} of ${all} went in. ${did ? `${did}. ` : ''}Not put in: ${missed}. ${purchase === null ? 'What was not put in is still here.' : 'What was not put in still waits on the purchase.'}`,
      bad: true,
      purchase,
    });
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

  const panel: SortEntry[] = open
    ? [...open.entries, ...open.units.map((u) => ({ id: u.id, read: u.serial, photos: 0, order: null, purchase: { model: u.model, part: u.part } }))]
    : [];

  return (
    <section className="inv-corr inv-corr--page unsorted-page" aria-label="Unsorted">
      <PageHeader
        title={`Unsorted (${total} waiting)`}
        actions={
          onReceive ? (
            <button type="button" className="btn btn-main" onClick={onReceive}>
              {receiveInto ? `Receive into ${receiveInto}` : 'Receive'}
            </button>
          ) : null
        }
        lede={`Things received on a phone, what a count found that Fathom did not know, and items sent from a purchase. ${canDraw ? 'Tick some to turn into a device, a spare or a part.' : 'Someone who can draw sorts them.'}`}
        testId="unsorted-head"
      />
      {request && !canDraw ? (
        <p className="inv-corr__refused" role="alert">
          You cannot draw in this design, so nothing was put in. It still waits on the purchase.
        </p>
      ) : null}
      <div className="unsorted-page__toolbar">
        {canDraw && total > 0 ? (
          <>
            <button type="button" className="btn" disabled={busy || open !== null} onClick={() => setTicked(ticked.size === ids.length ? new Set() : new Set(ids.slice(0, MAX_PER_DECISION)))}>
              {ticked.size === ids.length ? 'Untick all' : 'Tick all'}
            </button>
            <button
              type="button"
              className="btn btn-main"
              disabled={busy || open !== null || count === stuck.length || count > MAX_PER_DECISION}
              onClick={() => void openOn(chosen, chosenOffers.filter(takeable).map(offerRow), null)}
            >
              Sort ticked ({count - stuck.length})
            </button>
            {confirmDiscard ? (
              <>
                <span className="inv-page__muted">
                  Discard {plural(count, 'entry', 'entries')}?{chosen.length > 0 ? ' What was read and the photos are removed.' : ''}
                  {chosenOffers.length > 0 ? ' What came from a purchase waits on it again.' : ''}
                </span>
                <button type="button" className="btn btn-danger" disabled={busy} onClick={() => void discard()}>
                  Yes, discard
                </button>
                <button type="button" className="btn" onClick={() => setConfirmDiscard(false)}>
                  Cancel
                </button>
              </>
            ) : (
              <button type="button" className="btn" disabled={busy || open !== null || count === 0} onClick={() => setConfirmDiscard(true)}>
                Discard ticked
              </button>
            )}
          </>
        ) : null}
      </div>
      {said ? (
        <p className={said.bad ? 'inv-corr__refused' : 'inv-page__muted'} role={said.bad ? 'alert' : 'status'} data-testid="unsorted-said">
          {said.text}
          {said.purchase && onOpenPurchase ? (
            <>
              {' '}
              <button type="button" className="inv-page__link" onClick={() => onOpenPurchase(said.purchase!)}>
                Go to the purchase
              </button>
            </>
          ) : null}
        </p>
      ) : null}
      {open ? <SortPanel doc={doc} entries={panel} catalogue={props.catalogue} busy={busy} onSort={(c) => void sort(c)} onCancel={close} /> : null}
      {total === 0 && !open ? <p className="inv-page__muted">Nothing is waiting.{onReceive ? ' Receive boxes on a phone, and sort them here later.' : ''}</p> : null}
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
        {offered.map((o) => (
          <li key={o.entry} className={`unsorted-item${ticked.has(o.entry) ? ' unsorted-item--ticked' : ''}`} data-testid="unsorted-offer">
            {canDraw ? (
              <input type="checkbox" checked={ticked.has(o.entry)} disabled={busy} onChange={() => toggle(o.entry)} aria-label={`Choose ${[offerName(o), o.serial].filter(Boolean).join(' ')}`} />
            ) : (
              <span />
            )}
            <span className="unsorted-item__nophoto unsorted-item__bought">From a purchase</span>
            <span className="unsorted-item__body">
              <span className="unsorted-item__read">{offerName(o)}</span>
              <span className="unsorted-item__meta">
                {[o.serial ? `Serial ${o.serial}` : 'No serial', o.part && o.part !== offerName(o) ? o.part : null, `Sent by ${o.addedBy === accountId ? 'you' : o.addedByName} · ${when(o.createdAt)}`].filter(Boolean).join(' · ')}
              </span>
              {o.stale ? (
                <span className="unsorted-item__meta unsorted-item__warn">The purchase no longer offers this one. It can only be discarded.</span>
              ) : o.claimed && !o.claimMine ? (
                <span className="unsorted-item__meta unsorted-item__warn">Someone is putting it in now.</span>
              ) : null}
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
