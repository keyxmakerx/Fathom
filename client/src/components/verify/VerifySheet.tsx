// Verify, count mode (ADR-0094; VER-2): the Scan sheet stays open and each read is posted to the
// count with the bucket it landed in. Each result is a row in plain words with a running tally.
// Finish says what the records expected and the count did not see; those become "Mark missing?"
// for whoever reviews the count. A read that cannot be posted says so and keeps nothing here.

import { useEffect, useMemo, useRef, useState } from 'react';

import type { CountView } from '../../api/counts';
import type { Document } from '../../document/model';
import { ScanSheet } from '../phone/ScanSheet';
import { BUCKET_WORDS, makeCounter, scopeOf, tally, type CounterContext } from './classify';
import { postRead, seenOf, tallyOf, type RunRow } from './run';
import { isRefused, type CountsStore } from './useCounts';
import './verify.css';

export interface VerifySheetProps {
  doc: Document;
  ctx: CounterContext;
  store: CountsStore;
  count: CountView;
  /** Whether this person can review the count, for a "Review it" link once it is finished. */
  canDraw: boolean;
  /** Leave the sheet with the count still open: it can be picked up again from Counts. */
  onClose(): void;
  /** Open the finished count's page, for someone who can review it. */
  onReview?(countId: string): void;
}

const plural = (n: number, one: string, many = `${one}s`): string => `${n} ${n === 1 ? one : many}`;

export function VerifySheet({ doc, ctx, store, count, canDraw, onClose, onReview }: VerifySheetProps) {
  const scope = scopeOf(count);
  const counter = useMemo(() => (scope ? makeCounter(doc, scope, ctx) : null), [doc, scope?.id, scope?.kind, ctx.origin, ctx.designId]); // eslint-disable-line react-hooks/exhaustive-deps -- `scope` is derived from these.
  const seen = useRef(new Set<string>());
  const busy = useRef(new Set<string>());
  const [rows, setRows] = useState<RunRow[]>([]);
  const [met, setMet] = useState<Record<'found' | 'elsewhere' | 'unknown' | 'repeat', number>>({ found: 0, elsewhere: 0, unknown: 0, repeat: 0 });
  const [earlier, setEarlier] = useState(0);
  const [message, setMessage] = useState<string | null>(null);
  const [finished, setFinished] = useState<CountView | null>(null);
  const [finishing, setFinishing] = useState(false);
  const [version, setVersion] = useState(count.version);

  // Picked up again: what the count already holds is counted, so a second read of it says "already counted".
  useEffect(() => {
    let live = true;
    if (count.scanCount === 0) return undefined;
    void store.get(count.id).then((got) => {
      if (!live || isRefused(got) || !got.scans) return;
      seen.current = new Set([...seen.current, ...seenOf(got.scans)]);
      setMet((m) => {
        const t = tallyOf(got.scans!);
        return { found: m.found + t.found, elsewhere: m.elsewhere + t.elsewhere, unknown: m.unknown + t.unknown, repeat: m.repeat + t.repeat };
      });
      setEarlier(got.scans.length);
      setVersion(got.version);
    });
    return () => {
      live = false;
    };
  }, [count.id]); // eslint-disable-line react-hooks/exhaustive-deps -- once per count.

  if (counter === null) {
    return (
      <ScanSheet title="Verify" onResult={() => {}} onClose={onClose} message="This build cannot count that kind of place yet.">
        {null}
      </ScanSheet>
    );
  }

  const onRead = async (text: string) => {
    const key = text.trim().toLowerCase();
    if (busy.current.has(key)) return;
    busy.current.add(key);
    setMessage(null);
    try {
      const out = await postRead(store, counter, count, text, seen.current);
      if ('refused' in out) {
        setMessage(out.refused);
        return;
      }
      setRows((r) => [out.row, ...r].slice(0, 50));
      setMet((m) => ({ ...m, [out.row.bucket]: m[out.row.bucket] + 1 }));
    } finally {
      busy.current.delete(key);
    }
  };

  const finish = async () => {
    setFinishing(true);
    setMessage(null);
    const done = await store.finish({ id: count.id, version });
    setFinishing(false);
    if (isRefused(done)) {
      setMessage(done.refused);
      return;
    }
    setFinished(done);
  };

  const t = tally(counter.expected, seen.current);

  if (finished) {
    const notSeen = counter.expected.filter((e) => !seen.current.has(e.id));
    return (
      <div className="phone-scan verify-sheet" role="dialog" aria-modal="true" aria-label={`Counted ${counter.label}`}>
        <div className="phone-scan__head">
          <span className="phone-scan__title">Counted</span>
          <button type="button" className="phone-scan__close" onClick={onClose}>
            Done
          </button>
        </div>
        <p className="verify-sheet__headline" role="status" data-testid="verify-finished">
          {counter.label}: {t.seen} of {t.of} seen.
        </p>
        <p className="verify-sheet__muted">
          It now waits for someone who can draw to review it. Nothing in the design has changed.
          {met.elsewhere > 0 ? ` ${plural(met.elsewhere, 'thing')} turned up somewhere else.` : ''}
          {met.unknown > 0 ? ` ${met.unknown} ${met.unknown === 1 ? 'read was' : 'reads were'} not in Fathom.` : ''}
        </p>
        {notSeen.length > 0 ? (
          <section aria-label="Not seen">
            <h3 className="verify-sheet__head">Not seen ({notSeen.length})</h3>
            <p className="verify-sheet__muted">Each of these is a “Mark missing?” for the person who reviews the count.</p>
            <ul className="verify-rows" data-testid="verify-not-seen">
              {notSeen.map((e) => (
                <li key={e.id} className="verify-row">
                  <span className="verify-row__what">{e.title}</span>
                  {e.serial ? <span className="verify-row__mono">{e.serial}</span> : null}
                  <span className="verify-row__bucket">Mark missing?</span>
                </li>
              ))}
            </ul>
          </section>
        ) : (
          <p className="verify-sheet__muted">Everything the records expected was seen.</p>
        )}
        {canDraw && onReview ? (
          <button type="button" className="verify-sheet__go" onClick={() => onReview(count.id)}>
            Review it
          </button>
        ) : null}
      </div>
    );
  }

  return (
    <ScanSheet title={`Counting ${counter.label}`} message={message} onResult={(text) => void onRead(text)} onClose={onClose}>
      <div className="verify-sheet">
        <p className="verify-sheet__tally" role="status" data-testid="verify-tally">
          <b>
            {t.seen} of {t.of} seen
          </b>
          {met.elsewhere > 0 ? ` · ${met.elsewhere} somewhere else` : ''}
          {met.unknown > 0 ? ` · ${met.unknown} not in Fathom` : ''}
          {earlier > 0 ? ` · ${plural(earlier, 'read')} from before` : ''}
        </p>
        {rows.length > 0 ? (
          <ul className="verify-rows" aria-label="What was read" data-testid="verify-rows">
            {rows.map((r) => (
              <li key={r.id} className={`verify-row verify-row--${r.bucket}`}>
                <span className="verify-row__bucket">{BUCKET_WORDS[r.bucket]}</span>
                <span className="verify-row__what">{r.words}</span>
                {r.bucket === 'unknown' ? <span className="verify-row__mono">{r.text}</span> : null}
              </li>
            ))}
          </ul>
        ) : (
          <p className="verify-sheet__muted">Scan each thing in {counter.label}. Fathom says where each one lands.</p>
        )}
        <button type="button" className="verify-sheet__go" disabled={finishing} onClick={() => void finish()}>
          {finishing ? 'Finishing…' : 'Finish the count'}
        </button>
      </div>
    </ScanSheet>
  );
}
