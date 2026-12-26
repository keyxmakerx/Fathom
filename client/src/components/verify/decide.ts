// Accepting a finished count (ADR-0094 decision 5): the marks and notes it proposes are written as ONE undo
// step through the ordinary document functions, saved, and only then is the count marked accepted on
// the server. If the edit or its save fails the count is not marked accepted and stays waiting. The
// count is re-read first, so a count someone else just decided is not applied a second time.

import type { CountView } from '../../api/counts';
import type { Document } from '../../document/model';
import type { CounterContext } from './classify';
import { applyCount, reviewCount, untakable, type Picks } from './review';
import { isRefused, type CountsStore } from './useCounts';

export interface AcceptDeps {
  store: Pick<CountsStore, 'get' | 'decide'>;
  /** The design as it is now (the live one, not a render's copy). */
  getDoc(): Document | null;
  ctx: CounterContext;
  actor?: string;
  /** Writes the edit as one undo step and resolves once it is saved (`applyAndConfirm`). */
  apply(next: Document): Promise<{ refused: string } | void>;
}

export type AcceptResult =
  | { ok: true; count: CountView; wrote: number; skipped: string[] }
  | { ok: false; message: string; reload: boolean };

export async function acceptCount(deps: AcceptDeps, count: Pick<CountView, 'id' | 'version'>, picks: Picks): Promise<AcceptResult> {
  const fresh = await deps.store.get(count.id);
  if (isRefused(fresh)) return { ok: false, message: fresh.refused, reload: false };
  if (fresh.state !== 'finished' || fresh.version !== count.version) {
    return { ok: false, message: 'Someone else decided this count first, so nothing was changed. It has been reloaded.', reload: true };
  }
  const doc = deps.getDoc();
  if (doc === null) return { ok: false, message: 'No design is open.', reload: false };
  const review = reviewCount(doc, fresh, deps.ctx);
  if (review === null) return { ok: false, message: 'This build cannot accept a count of that kind of place yet.', reload: false };

  let next: Document;
  try {
    next = applyCount(doc, fresh, review, picks, deps.actor ? { actor: deps.actor } : undefined);
  } catch (e) {
    return { ok: false, message: `The edit could not be made${e instanceof Error && e.message ? ` (${e.message})` : ''}, so the count is still waiting.`, reload: false };
  }
  const skipped = untakable(review, picks);
  const wrote = next === doc ? 0 : next.batches.length - doc.batches.length;
  if (next !== doc) {
    const saved = await deps.apply(next);
    if (saved && 'refused' in saved) return { ok: false, message: `The edit could not be saved, so the count is still waiting. ${saved.refused}`, reload: false };
  }
  const decided = await deps.store.decide(fresh, 'accept');
  if (isRefused(decided)) {
    return {
      ok: false,
      reload: decided.conflict === true,
      message: decided.conflict
        ? 'The changes were made, but someone else decided the count first. It has been reloaded; check it before accepting again.'
        : `The changes were made, but the count could not be marked accepted (${decided.refused}). Undo the edit, or accept again.`,
    };
  }
  return { ok: true, count: decided, wrote, skipped };
}
