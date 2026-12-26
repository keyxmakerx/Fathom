// Reading NetBird into the VPN screen (ADR-0114 §7). A Steward who can draw reads a NetBird host that has a confirmed key;
// the reading comes back through the server's gate and is compared HERE with the open design: New, Match, Differs, Gone, or
// Unmatched (never guessed). Nothing is written until Accept, then as one undo step, and "Gone" is never ticked for you.

import { useContext, useMemo, useState, type JSX } from 'react';

import { describeError } from '../../api/invitations';
import { fetchNetBirdHosts, readNetBirdHost, type NetBirdHost, type ReadAnswer } from '../../api/netbirdHosts';
import type { Document } from '../../document/model';
import { acceptNetBird, readNetBirdReading, reviewNetBird, type NetBirdReading, type ReviewRow, type RowState } from '../../document/netbirdReview';
import { getSession } from '../../state/sessionState';
import { ReadingContext } from '../reading/store';
import { VaultModal } from '../vault/Modal';

const CHIP: Record<RowState, string> = { match: 'Match', new: 'New', differ: 'Differs', gone: 'Gone', unmatched: 'Not matched' };
const KIND: Record<ReviewRow['kind'], string> = { peer: 'Peers', group: 'Groups', resource: 'Resources', policy: 'Policies', service: 'Services' };
const KINDS: ReviewRow['kind'][] = ['peer', 'group', 'resource', 'policy', 'service'];

/** What was left out of a reading, in words: counted by the reader, never copied. */
export function leftOutWords(a: Pick<ReadAnswer, 'notModelled' | 'drops' | 'withheld' | 'incomplete' | 'failed'>): string[] {
  const out: string[] = [];
  for (const [what, n] of Object.entries(a.notModelled)) out.push(`${n} ${what}`);
  if (a.drops > 0) out.push(`${a.drops} ${a.drops === 1 ? 'text that looked like a secret was' : 'texts that looked like secrets were'} dropped by the reader`);
  if (a.withheld > 0) out.push(`${a.withheld} ${a.withheld === 1 ? 'text was' : 'texts were'} withheld by the server`);
  for (const k of Object.keys(a.failed)) out.push(`${k} could not be read`);
  for (const w of a.incomplete) if (!(w in a.failed)) out.push(`${w} was cut short, so nothing there is marked Gone`);
  return out;
}

export interface NetBirdReviewViewProps {
  host: string;
  rows: readonly ReviewRow[];
  routes: number | null;
  leftOut: readonly string[];
  canDraw: boolean;
  ticked: ReadonlySet<string>;
  onFlip: (key: string) => void;
  onAccept: () => void;
  refusal: string;
}

/** The review, as a table per kind: what NetBird says against what the design says. */
export function NetBirdReviewView(p: NetBirdReviewViewProps): JSX.Element {
  const counted = p.rows.filter((r) => r.writes && p.ticked.has(r.key) && r.needs.every((n) => p.ticked.has(n)));
  return (
    <div className="pve-review" data-testid="nb-review">
      <div className="pve-review__head">
        <span className="muted">
          {p.host}
          {p.routes !== null ? ` · ${p.routes} ${p.routes === 1 ? 'route' : 'routes'} read, not drawn` : ''}
        </span>
        {p.canDraw ? (
          <button type="button" className="btn-main" disabled={counted.length === 0} onClick={p.onAccept} data-testid="nb-accept">
            Accept {counted.length} ticked
          </button>
        ) : null}
      </div>
      {p.rows.length === 0 ? <div className="small muted">NetBird listed nothing this network can hold.</div> : null}
      {KINDS.map((k) => {
        const rows = p.rows.filter((r) => r.kind === k);
        if (rows.length === 0) return null;
        return (
          <section key={k} className="nbr__group" data-testid={`nb-group-${k}`}>
            <div className="nbr__title">
              {KIND[k]} <span className="muted">{rows.length}</span>
            </div>
            <table className="pve-table">
              <thead>
                <tr>
                  <th aria-label="Ticked" />
                  <th>Thing</th>
                  <th>What NetBird says</th>
                  <th>What the design says</th>
                  <th aria-label="State" />
                </tr>
              </thead>
              <tbody>
                {rows.map((r) => (
                  <tr key={r.key} className={`pve-row pve-row--${r.state === 'unmatched' ? 'gone' : r.state}`} data-testid={`nb-row-${r.key}`}>
                    <td>
                      {r.writes ? (
                        <input type="checkbox" checked={p.ticked.has(r.key)} disabled={!p.canDraw} onChange={() => p.onFlip(r.key)} aria-label={r.state === 'gone' ? `Remove ${r.thing} from the design` : `Accept ${r.thing}`} />
                      ) : (
                        <span className="pve-nothing" aria-label="Nothing to change" />
                      )}
                    </td>
                    <td>
                      <b>{r.thing}</b> <span className="muted">{r.sub}</span>
                    </td>
                    <td>{r.says}</td>
                    <td className="muted">{r.design}</td>
                    <td>
                      <span className={`pve-chip pve-chip--${r.state === 'unmatched' ? 'gone' : r.state}`}>{CHIP[r.state]}</span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
        );
      })}
      {p.refusal ? <div className="read-fail">{p.refusal}</div> : null}
      {p.leftOut.length > 0 ? (
        <div className="small muted" data-testid="nb-left-out">
          Left out, counted and never copied: {p.leftOut.join('; ')}.
        </div>
      ) : null}
      <div className="small muted">
        Peers are matched by the id stored on a VPN member, then by VPN address, then by a whole hostname that names one device; never by MAC, serial or place. Everything else is matched by name inside
        this network, and two with one name are left for you. “Gone” is never ticked for you.
      </div>
    </div>
  );
}

const startTicks = (rows: readonly ReviewRow[]): Set<string> => new Set(rows.filter((r) => r.writes && r.ticked).map((r) => r.key));

export interface ReadDialogProps {
  doc: Document;
  overlayId: string;
  reading: NetBirdReading;
  answer: Pick<ReadAnswer, 'incomplete' | 'notModelled' | 'drops' | 'withheld' | 'failed'>;
  host: string;
  canDraw: boolean;
  applyDocChange: (next: Document) => void;
  onClose: () => void;
}

export function ReadDialog({ doc, overlayId, reading, answer, host, canDraw, applyDocChange, onClose }: ReadDialogProps): JSX.Element {
  const rows = useMemo(() => reviewNetBird(doc, overlayId, reading, answer.incomplete), [doc, overlayId, reading, answer.incomplete]);
  const [ticked, setTicked] = useState<ReadonlySet<string>>(() => startTicks(rows));
  const [refusal, setRefusal] = useState('');
  const flip = (key: string) =>
    setTicked((t) => {
      const next = new Set(t);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  const accept = () => {
    const keys = rows.filter((r) => r.writes && ticked.has(r.key) && r.needs.every((n) => ticked.has(n))).map((r) => r.key);
    const s = getSession();
    try {
      applyDocChange(acceptNetBird(doc, overlayId, reading, keys, answer.incomplete, s ? { actor: s.accountId } : {}));
      onClose();
    } catch (e) {
      setRefusal(e instanceof Error ? e.message : String(e));
    }
  };
  return (
    <VaultModal title={`${host} · what NetBird says`} onClose={onClose} wide testId="nb-read">
      <NetBirdReviewView host={host} rows={rows} routes={reading.routes} leftOut={leftOutWords(answer)} canDraw={canDraw} ticked={ticked} onFlip={flip} onAccept={accept} refusal={refusal} />
    </VaultModal>
  );
}

type Stage =
  | { at: 'idle' }
  | { at: 'choose'; hosts: NetBirdHost[] }
  | { at: 'reading'; host: NetBirdHost }
  | { at: 'review'; host: NetBirdHost; reading: NetBirdReading; answer: ReadAnswer }
  | { at: 'failed'; message: string };

/** The Read button in the VPN screen's NetBird part. A Steward who can draw; the server decides and says why not. */
export function NetBirdRead({ doc, overlayId, applyDocChange, canDraw }: { doc: Document; overlayId: string; applyDocChange: (next: Document) => void; canDraw: boolean }): JSX.Element | null {
  const place = useContext(ReadingContext);
  const [stage, setStage] = useState<Stage>({ at: 'idle' });
  if (place === null || !canDraw) return null;
  const org = place.organisation;
  const begin = () => {
    fetchNetBirdHosts(org).then(
      (r) => {
        const ready = r.hosts.filter((h) => h.confirmed.length > 0);
        if (ready.length === 0) setStage({ at: 'failed', message: r.hosts.length === 0 ? 'No NetBird is listed. A Steward adds one under Steward › Device reading.' : 'No NetBird has a confirmed key yet. A Steward confirms what Fathom is shown under Steward › Device reading, and then it can be read.' });
        else if (ready.length === 1) void run(ready[0]!);
        else setStage({ at: 'choose', hosts: ready });
      },
      (e: unknown) => setStage({ at: 'failed', message: describeError(e) }),
    );
  };
  const run = async (host: NetBirdHost) => {
    setStage({ at: 'reading', host });
    try {
      const a = await readNetBirdHost(org, place.design, host.id);
      if (a.outcome !== 'read') {
        setStage({ at: 'failed', message: a.failure?.message ?? 'NetBird did not answer.' });
        return;
      }
      const reading = readNetBirdReading(a.reading);
      if (!reading) setStage({ at: 'failed', message: 'That reading is not one Fathom can show. Read it again.' });
      else setStage({ at: 'review', host, reading, answer: a });
    } catch (e) {
      setStage({ at: 'failed', message: describeError(e) });
    }
  };
  return (
    <div className="nbr" data-testid="nb-read-bar">
      <button type="button" disabled={stage.at === 'reading'} onClick={begin} data-testid="nb-read-button">
        {stage.at === 'reading' ? 'Reading NetBird…' : 'Read from NetBird'}
      </button>
      <span className="vpns__note">A Steward’s read-only look at the groups, policies, resources and services NetBird holds. You choose what goes in.</span>
      {stage.at === 'choose' ? (
        <span className="nbr__choose">
          {stage.hosts.map((h) => (
            <button key={h.id} type="button" onClick={() => void run(h)}>
              {h.name}
            </button>
          ))}
        </span>
      ) : null}
      {stage.at === 'failed' ? (
        <p className="vpns__error" role="alert">
          {stage.message}
        </p>
      ) : null}
      {stage.at === 'review' ? (
        <ReadDialog doc={doc} overlayId={overlayId} reading={stage.reading} answer={stage.answer} host={stage.host.name} canDraw={canDraw} applyDocChange={applyDocChange} onClose={() => setStage({ at: 'idle' })} />
      ) : null}
    </div>
  );
}
