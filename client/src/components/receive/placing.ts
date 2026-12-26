// Holding received units while they are sorted, and telling which drawn on-order item one of them
// may be (ADR-0111 decisions 7.2 and 7.9).
//
// A claim is the server's: a new node id for this person and design, for 15 minutes. It is asked
// for when the sort panel opens, so that two people do not sort the same unit; released when the
// panel is closed without saving; and asked for again, with a new id, when it has run out or when
// what the unit is to be has changed. The ids held are remembered for this tab, so that a reload
// does not leave the person locked out by their own claims.

import type { Claim, ClaimFrom, NodeChoice } from '../../api/placing';
import type { Document } from '../../document/model';
import { listStock, type Condition, type StockItemView } from '../../document/stock';

/** One unit to place: from a purchase's slip, or from an Unsorted offer. */
export interface PlaceRow extends ClaimFrom {
  serial: string;
  model: string;
  part: string;
  condition: Condition | null;
}

export interface ClaimCalls {
  claim(items: readonly (ClaimFrom & { kind: NodeChoice })[]): Promise<Claim[]>;
  release(nodes: readonly string[]): Promise<void>;
}

export interface Memory {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

/** A claim this close to its end is asked for again before it is relied on. */
export const CLAIM_MARGIN_MS = 60_000;

/** Claim and release calls go one after another for a design, so that a release made as a panel
 * closes cannot arrive after the next panel's claim. */
const queues = new Map<string, Promise<unknown>>();

export class ClaimHold {
  private held = new Map<string, { node: string; kind: NodeChoice; until: number }>();
  /** Set while a change using the claimed ids is on its way: releasing then would have it refused. */
  sending = false;

  private readonly design: string;
  private readonly calls: ClaimCalls;
  private readonly memory: Memory | null;
  private readonly now: () => number;

  constructor(design: string, calls: ClaimCalls, memory: Memory | null, now: () => number = Date.now) {
    this.design = design;
    this.calls = calls;
    this.memory = memory;
    this.now = now;
  }

  private get key(): string {
    return `fathom-claims:${this.design}`;
  }

  private queued<T>(run: () => Promise<T>): Promise<T> {
    const next = (queues.get(this.design) ?? Promise.resolve()).then(run, run);
    queues.set(
      this.design,
      next.catch(() => undefined),
    );
    return next;
  }

  private remembered(): string[] {
    try {
      const v: unknown = JSON.parse(this.memory?.getItem(this.key) ?? '[]');
      return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];
    } catch {
      return [];
    }
  }

  private remember(): void {
    const nodes = [...this.held.values()].map((h) => h.node);
    if (nodes.length === 0) this.memory?.removeItem(this.key);
    else this.memory?.setItem(this.key, JSON.stringify(nodes));
  }

  /** Lets go of claims an earlier page of this tab left running. */
  releaseLeftOver(): Promise<void> {
    return this.queued(async () => {
      if (this.held.size > 0) return;
      const left = this.remembered();
      if (left.length === 0) return;
      await this.calls.release(left);
      this.memory?.removeItem(this.key);
    });
  }

  /** The node id for each of `wanted`, claiming what is not held, held for the other kind, or
   * about to run out. All or none. `fresh` lets every held claim go first. */
  ensure(wanted: readonly (ClaimFrom & { kind: NodeChoice })[], fresh = false): Promise<Map<string, string>> {
    return this.queued(async () => {
      const stale = wanted.filter((w) => {
        const h = this.held.get(w.id);
        return fresh || h === undefined || h.kind !== w.kind || h.until * 1000 - this.now() <= CLAIM_MARGIN_MS;
      });
      const old = stale.flatMap((w) => this.held.get(w.id)?.node ?? []);
      if (old.length > 0) {
        await this.calls.release(old);
        for (const w of stale) this.held.delete(w.id);
        this.remember();
      }
      if (stale.length > 0) {
        const made = await this.calls.claim(stale);
        for (const c of made) this.held.set(c.id, { node: c.node, until: c.until, kind: stale.find((w) => w.id === c.id)!.kind });
        this.remember();
      }
      return new Map(wanted.map((w) => [w.id, this.held.get(w.id)!.node]));
    });
  }

  /** The claims that became homes: nothing is left to release. */
  placed(ids: readonly string[]): void {
    for (const id of ids) this.held.delete(id);
    this.remember();
  }

  /** Lets go of these, or of everything held. */
  release(ids?: readonly string[]): Promise<void> {
    return this.queued(async () => {
      if (this.sending) return;
      const gone = (ids ?? [...this.held.keys()]).filter((id) => this.held.has(id));
      if (gone.length === 0) return;
      const nodes = gone.map((id) => this.held.get(id)!.node);
      for (const id of gone) this.held.delete(id);
      this.remember();
      await this.calls.release(nodes);
    });
  }
}

/** The server's two reasons that a new claim answers: the one held ran out, or it was spent. */
export const claimRanOut = (why: string): boolean => why.startsWith('the claim on it has run out') || why.startsWith('it was placed or claimed once already');

// ---------------------------------------------------------------------------
// What was drawn as coming
// ---------------------------------------------------------------------------

export interface MatchRow {
  id: string;
  model: string;
  part: string;
  serial: string;
  /** To be a device to place. */
  device: boolean;
}

export interface OrderMatch {
  item: StockItemView;
  /** The rows that could be it, those with its serial first. */
  rows: string[];
}

const norm = (s: string): string => s.trim().toLowerCase();

/** The items on order or in transit that some of `rows` could be: the same model or part number, or
 * the same serial. It is only ever asked, never assumed. */
export function orderMatches(doc: Document, rows: readonly MatchRow[]): OrderMatch[] {
  return listStock(doc, { states: ['on_order', 'in_transit'] }).flatMap((item) => {
    const serial = item.serial === null ? '' : norm(item.serial);
    const model = item.model === null ? '' : norm(item.model);
    const same = (r: MatchRow) => serial !== '' && norm(r.serial) === serial;
    const could = rows.filter((r) => (!r.device || item.part === 'device') && (same(r) || (model !== '' && (norm(r.model) === model || norm(r.part) === model))));
    return could.length > 0 ? [{ item, rows: [...could.filter(same), ...could.filter((r) => !same(r))].map((r) => r.id) }] : [];
  });
}

/** Which row ends which drawn item, for the items answered yes: each row at most one, and no
 * item more than it counts. */
export function assignOrdered(matches: readonly OrderMatch[], yes: ReadonlySet<string>): Map<string, string> {
  const out = new Map<string, string>();
  for (const m of matches) {
    if (!yes.has(m.item.id)) continue;
    let left = m.item.count;
    for (const row of m.rows) {
      if (left === 0) break;
      if (out.has(row)) continue;
      out.set(row, m.item.id);
      left -= 1;
    }
  }
  return out;
}
