// Counts, in Inventory (ADR-0094; VER-3): the counts waiting for review, and one count's page. Anyone
// with Read sees their own; someone with Draw sees every open and finished count, ticks the rows to act
// on, and accepts them as ONE undo step ("accepted the count of IDF-2") or dismisses the count. Nothing
// a count says changes the design until someone with Draw accepts it.

import { useEffect, useMemo, useState, type ReactNode } from 'react';

import type { CountView } from '../../api/counts';
import type { Document } from '../../document/model';
import { BUCKET_WORDS, scopeLabel, scopeNoun, scopeOf, type CounterContext } from './classify';
import { acceptCount } from './decide';
import {
  countDay,
  elsewhereKey,
  elsewhereNote,
  elsewhereTickable as canTickElsewhere,
  foundKey,
  missingKey,
  missingNote,
  notSeenTickable,
  reviewCount,
  type NotSeenRow,
  type Review,
} from './review';
import { isRefused } from './useCounts';
import type { VerifyApi } from './useVerify';
import './verify.css';
import { plural } from '../../util/words.ts';

const when = (ms: number): string => new Date(ms).toLocaleString('en-GB', { day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit' });

/** "rack R1", "store Spares", "site IDF-2": what a count was of. */
export function countTitle(doc: Document, c: Pick<CountView, 'scope' | 'scopeKind'>): string {
  const scope = scopeOf(c);
  return scope === null ? `${scopeNoun(c.scopeKind)}` : `${scopeNoun(c.scopeKind)} ${scopeLabel(doc, scope)}`;
}

const STATE_WORDS: Record<CountView['state'], string> = {
  open: 'being counted',
  finished: 'waiting for review',
  accepted: 'accepted',
  dismissed: 'dismissed',
};

export interface CountsListProps {
  api: VerifyApi;
  doc: Document;
  onOpen(countId: string): void;
}

export function CountsList({ api, doc, onOpen }: CountsListProps) {
  const { store } = api;
  const list = store.list;
  const waiting = list.filter((c) => c.state === 'finished').sort((a, b) => (b.finishedAt ?? b.createdAt) - (a.finishedAt ?? a.createdAt));
  const open = list.filter((c) => c.state === 'open').sort((a, b) => b.createdAt - a.createdAt);
  const decided = list.filter((c) => c.state === 'accepted' || c.state === 'dismissed').sort((a, b) => (b.decidedAt ?? 0) - (a.decidedAt ?? 0));
  const [refused, setRefused] = useState<string | null>(null);

  const row = (c: CountView, actions: ReactNode) => (
    <li key={c.id} data-testid="count-row">
      <button type="button" className="inv-page__link-inline verify-list__title" onClick={() => onOpen(c.id)}>
        Count of {countTitle(doc, c)}
      </button>
      <span className="inv-page__muted">
        {c.startedBy === api.accountId ? 'You' : c.startedByName} · {when(c.createdAt)} · {plural(c.scanCount, 'read')} · {STATE_WORDS[c.state]}
        {c.state === 'accepted' || c.state === 'dismissed' ? ` ${when(c.decidedAt ?? c.createdAt)}` : ''}
      </span>
      {actions}
    </li>
  );

  return (
    <section className="inv-corr inv-corr--page verify-list" aria-label="Counts">
      <h3 className="inv-path__head">Counts waiting for review ({waiting.length})</h3>
      {waiting.length === 0 ? <p className="inv-page__muted">Nothing is waiting. Start one with Verify here, or from a rack or store page.</p> : null}
      <ul className="inv-corr__waiting">{waiting.map((c) => row(c, null))}</ul>

      {open.length > 0 ? (
        <>
          <h3 className="inv-path__head">Being counted ({open.length})</h3>
          <ul className="inv-corr__waiting">
            {open.map((c) =>
              row(
                c,
                c.startedBy === api.accountId || api.canDraw ? (
                  <span className="inv-corr__decide">
                    {c.startedBy === api.accountId ? (
                      <button type="button" onClick={() => api.resume(c)}>
                        Keep counting
                      </button>
                    ) : null}
                    <button
                      type="button"
                      onClick={() => {
                        setRefused(null);
                        void store.finish(c).then((done) => {
                          if (isRefused(done)) setRefused(done.refused);
                        });
                      }}
                    >
                      Finish
                    </button>
                  </span>
                ) : null,
              ),
            )}
          </ul>
        </>
      ) : null}
      {refused ? (
        <p className="inv-corr__refused" role="alert">
          {refused}
        </p>
      ) : null}

      {decided.length > 0 ? (
        <>
          <h3 className="inv-path__head">Decided lately</h3>
          <ul className="inv-corr__waiting">{decided.map((c) => row(c, null))}</ul>
        </>
      ) : null}
    </section>
  );
}

export interface CountPageProps {
  api: VerifyApi;
  /** The design as it is on screen. */
  doc: Document;
  /** The design as it is now, for accepting. */
  getDoc(): Document | null;
  ctx: CounterContext;
  countId: string;
  actor?: string;
  /** Writes an edit as one undo step and resolves once it is saved. */
  apply(next: Document): Promise<{ refused: string } | void>;
  /** "Open it": the thing's own page. */
  onOpenItem(nodeId: string): void;
  onBack(): void;
}

export function CountPage({ api, doc, getDoc, ctx, countId, actor, apply, onOpenItem, onBack }: CountPageProps) {
  const { store } = api;
  const [count, setCount] = useState<CountView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [ticked, setTicked] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  const [confirmDismiss, setConfirmDismiss] = useState(false);

  const load = async () => {
    const got = await store.get(countId);
    if (isRefused(got)) setError(got.refused);
    else {
      setError(null);
      setCount(got);
    }
  };
  useEffect(() => {
    setCount(null);
    setTicked(new Set());
    setDone(null);
    void load();
  }, [countId]); // eslint-disable-line react-hooks/exhaustive-deps -- reload for another count.

  const review = useMemo<Review | null>(() => (count ? reviewCount(doc, count, ctx) : null), [doc, count, ctx.origin, ctx.designId]); // eslint-disable-line react-hooks/exhaustive-deps -- `ctx` is two strings.

  if (error && !count) {
    return (
      <section className="inv-corr inv-corr--page" aria-label="Count">
        <button type="button" className="inv-page__link-inline" onClick={onBack}>
          Back to Counts
        </button>
        <p className="inv-corr__refused" role="alert">
          {error}
        </p>
      </section>
    );
  }
  if (!count) return <p className="inv-page__muted">Opening the count…</p>;
  if (!review) {
    return (
      <section className="inv-corr inv-corr--page" aria-label="Count">
        <h3 className="inv-path__head">Count of {scopeNoun(count.scopeKind)}</h3>
        <p className="inv-page__muted">This build cannot show a count of that kind of place yet.</p>
      </section>
    );
  }

  const toggle = (key: string) =>
    setTicked((t) => {
      const next = new Set(t);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });

  const accept = async (keys: ReadonlySet<string>) => {
    setBusy(true);
    setDone(null);
    setError(null);
    const out = await acceptCount({ store, getDoc, ctx, actor, apply }, count, { ticked: keys });
    setBusy(false);
    if (!out.ok) {
      setError(out.message);
      if (out.reload) {
        await load();
        void store.refresh();
      }
      return;
    }
    setCount({ ...count, ...out.count, scans: count.scans });
    setTicked(new Set());
    setDone(
      out.wrote > 0
        ? `Accepted. It was all written as one change; Undo takes it all back.${out.skipped.length ? ` No note could be written for ${out.skipped.join(', ')}.` : ''}`
        : 'Accepted. Nothing in the design needed changing.',
    );
    void store.refresh();
  };

  const dismiss = async () => {
    setBusy(true);
    setError(null);
    const out = await store.decide(count, 'dismiss');
    setBusy(false);
    setConfirmDismiss(false);
    if (isRefused(out)) {
      setError(out.refused);
      if (out.conflict) {
        await load();
        void store.refresh();
      }
      return;
    }
    setCount({ ...count, ...out, scans: [] });
    setDone('Dismissed. The text that was read has been removed from the count.');
  };

  return (
    <CountBody
      count={count}
      review={review}
      canDraw={api.canDraw}
      you={count.startedBy === api.accountId}
      ticked={ticked}
      busy={busy}
      error={error}
      done={done}
      confirmDismiss={confirmDismiss}
      onToggle={toggle}
      onAccept={(keys) => void accept(keys)}
      onAskDismiss={setConfirmDismiss}
      onDismiss={() => void dismiss()}
      onOpenItem={onOpenItem}
      onBack={onBack}
    />
  );
}

export interface CountBodyProps {
  count: CountView;
  review: Review;
  canDraw: boolean;
  /** The signed-in person started this count. */
  you: boolean;
  ticked: ReadonlySet<string>;
  busy: boolean;
  error: string | null;
  done: string | null;
  confirmDismiss: boolean;
  onToggle(key: string): void;
  onAccept(keys: ReadonlySet<string>): void;
  onAskDismiss(asking: boolean): void;
  onDismiss(): void;
  onOpenItem(nodeId: string): void;
  onBack(): void;
}

/** A count laid out by bucket, with the tick boxes and the three decisions. Presentational. */
export function CountBody(props: CountBodyProps) {
  const { count, review, canDraw, you, ticked, busy, error, done, confirmDismiss, onToggle, onAccept, onAskDismiss, onDismiss, onOpenItem, onBack } = props;
  const canAct = canDraw && count.state === 'finished';
  const elsewhereTickable = review.elsewhere.filter(canTickElsewhere).map((r) => elsewhereKey(r.node));
  const missingTickable = review.notSeen.filter(notSeenTickable).map((r) => missingKey(r.node));
  const foundTickable = review.found.filter((r) => r.missing !== null).map((r) => foundKey(r.node));
  const allTickable = [...elsewhereTickable, ...missingTickable, ...foundTickable];
  const sinceWords = (since: string) => (since === '' ? '' : ` since ${since}`);
  const notSeenWords = (r: NotSeenRow): string => {
    if (r.missing !== null) return `It is already marked missing${sinceWords(r.missing)}.`;
    if (r.as === 'mark') return canAct ? `Mark missing? Accepting marks it missing since ${countDay(count)}.` : 'Mark missing?';
    if (r.noteOn === null) return 'Fathom cannot hold a note on this kind of thing yet.';
    return canAct ? `Mark missing? Accepting adds the note “${missingNote(review.label, count)}”.` : 'Mark missing?';
  };
  const who = you ? 'You' : count.startedByName;
  const tickedHere = new Set([...ticked].filter((k) => allTickable.includes(k)));
  return (
    <section className="inv-corr inv-corr--page verify-page" aria-label={`Count of ${review.label}`} data-testid="count-page">
      <button type="button" className="inv-page__link-inline" onClick={onBack}>
        Back to Counts
      </button>
      <h3 className="inv-path__head">
        Count of {scopeNoun(count.scopeKind)} {review.label}
      </h3>
      <p className="inv-page__muted" data-testid="count-who">
        Counted by {who} on {when(count.createdAt)} · {plural(count.scanCount, 'read')} · {STATE_WORDS[count.state]}
        {count.decidedAt ? ` ${when(count.decidedAt)}` : ''}
      </p>
      {!review.scopeExists ? <p className="inv-corr__refused">This {scopeNoun(count.scopeKind)} is no longer in the design, so there is nothing to compare it with.</p> : null}
      {count.state === 'dismissed' ? <p className="inv-page__muted">Dismissed. The text that was read has been removed.</p> : null}
      {!canDraw && count.state === 'finished' ? <p className="inv-page__muted">Someone who can draw will review this. Nothing in the design changes until they accept it.</p> : null}
      {error ? (
        <p className="inv-corr__refused" role="alert">
          {error}
        </p>
      ) : null}
      {done ? (
        <p className="inv-page__muted" role="status" data-testid="count-done">
          {done}
        </p>
      ) : null}

      <h4 className="verify-page__head">
        {BUCKET_WORDS.found} ({review.found.length})
      </h4>
      <ul className="inv-page__list" data-testid="bucket-found">
        {review.found.length === 0 ? <li className="inv-page__muted">Nothing was found.</li> : null}
        {review.found.map((r) =>
          r.missing !== null && count.state !== 'dismissed' ? (
            <li key={r.node}>
              <label>
                {canAct ? <input type="checkbox" checked={ticked.has(foundKey(r.node))} disabled={busy} onChange={() => onToggle(foundKey(r.node))} aria-label={`Clear the missing mark on ${r.title}`} /> : null}
                <span>{r.title}</span>
              </label>
              <span className="inv-page__muted">
                {r.where}. It was marked missing{sinceWords(r.missing)}.{canAct ? ' Accepting clears the mark.' : ''}
              </span>
            </li>
          ) : (
            <li key={r.node}>
              <span>{r.title}</span>
              <span className="inv-page__muted">{r.where}</span>
            </li>
          ),
        )}
      </ul>

      <h4 className="verify-page__head">
        {BUCKET_WORDS.elsewhere} ({review.elsewhere.length})
      </h4>
      <ul className="inv-page__list verify-page__ticks" data-testid="bucket-elsewhere">
        {review.elsewhere.length === 0 ? <li className="inv-page__muted">Nothing turned up in the wrong place.</li> : null}
        {review.elsewhere.map((r) => {
          const key = elsewhereKey(r.node);
          return (
            <li key={r.node}>
              <label>
                {canAct ? <input type="checkbox" checked={ticked.has(key)} disabled={!canTickElsewhere(r) || busy} onChange={() => onToggle(key)} aria-label={`Note that ${r.title} was seen in ${review.label}`} /> : null}
                <span>{r.title}</span>
              </label>
              <span className="inv-page__muted">
                The records put it at {r.recordsSay}.{' '}
                {r.noteOn === null ? 'Fathom cannot hold a note on this kind of thing yet.' : `Accepting adds the note “${elsewhereNote(review.label, r)}”.`}
                {r.missing !== null && count.state !== 'dismissed' ? ` It was marked missing${sinceWords(r.missing)}; accepting clears the mark.` : ''}
              </span>
              <button type="button" className="inv-page__link-inline" onClick={() => onOpenItem(r.node)}>
                Open it
              </button>
            </li>
          );
        })}
      </ul>

      <h4 className="verify-page__head">
        {BUCKET_WORDS.unknown} ({review.unknown.length})
      </h4>
      <ul className="inv-page__list" data-testid="bucket-unknown">
        {review.unknown.length === 0 ? <li className="inv-page__muted">Everything read was in Fathom.</li> : null}
        {review.unknown.map((r) => (
          <li key={r.id}>
            <span className="inv-page__mono">{r.read || (count.state === 'accepted' ? '(in Unsorted)' : '(removed)')}</span>
            <span className="inv-page__muted">
              Read by {r.by}. {count.state === 'accepted' ? 'Moved to Unsorted when the count was accepted.' : 'Accepting the count puts it in Unsorted, to sort into the design.'}
            </span>
          </li>
        ))}
      </ul>

      <h4 className="verify-page__head">Not seen ({review.notSeen.length})</h4>
      <ul className="inv-page__list verify-page__ticks" data-testid="bucket-not-seen">
        {review.notSeen.length === 0 ? <li className="inv-page__muted">Everything the records expected was seen.</li> : null}
        {review.notSeen.map((r) => {
          const key = missingKey(r.node);
          return (
            <li key={r.node}>
              <label>
                {canAct ? <input type="checkbox" checked={ticked.has(key)} disabled={!notSeenTickable(r) || busy} onChange={() => onToggle(key)} aria-label={`Mark ${r.title} missing`} /> : null}
                <span>{r.title}</span>
                {r.serial ? <span className="inv-page__mono"> {r.serial}</span> : null}
              </label>
              <span className="inv-page__muted">
                {r.recordsSay}. {notSeenWords(r)}
              </span>
            </li>
          );
        })}
      </ul>
      {review.repeats > 0 ? <p className="inv-page__muted">{plural(review.repeats, 'read')} of something already counted, said once.</p> : null}

      {canAct ? (
        <div className="inv-corr__decide verify-page__actions">
          <button type="button" disabled={busy || tickedHere.size === 0} onClick={() => onAccept(tickedHere)}>
            Accept ticked ({tickedHere.size})
          </button>
          <button type="button" disabled={busy} onClick={() => onAccept(new Set(allTickable))}>
            Accept all
          </button>
          {confirmDismiss ? (
            <>
              <span className="inv-page__muted">Dismiss this count and remove what was read?</span>
              <button type="button" disabled={busy} onClick={onDismiss}>
                Yes, dismiss
              </button>
              <button type="button" onClick={() => onAskDismiss(false)}>
                Cancel
              </button>
            </>
          ) : (
            <button type="button" disabled={busy} onClick={() => onAskDismiss(true)}>
              Dismiss
            </button>
          )}
        </div>
      ) : null}
    </section>
  );
}
