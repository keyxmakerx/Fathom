// Whose a paste is. The wasm module has no account to read: it stamps every record and op a paste writes with
// `UserId::LOCAL` (`shell.rs`'s two paste doors, and no frame carries an author). The server refuses a change whose
// provenance names anyone but the signed-in account (`WrongAuthor`, `fathom-workspace`'s change check; ADR-0053 §3), so
// the document a paste hands back is attributed here, once, before anything adopts it. `Mirror.pasteInto` is the one
// caller: every door that pastes (the canvas card, a device's Config drawer, a dropped folder, a sample) goes through it.

import { LOCAL_ACTOR, type Batch, type Document, type Op } from './model';

/**
 * `doc` with what its LAST batch wrote naming `actor` instead of `LOCAL_ACTOR`: the provenance records that batch's
 * ops name, and the `by` of its tombstones and revivals. Nothing earlier in `doc` is touched, whoever it names; a
 * record the last batch names that is not `LOCAL_ACTOR` is left as it is. Returns `doc` itself when there is nothing
 * to change.
 */
export function attributeLastBatch(doc: Document, actor: string): Document {
  const last = doc.batches[doc.batches.length - 1];
  if (last === undefined || actor === LOCAL_ACTOR) return doc;
  const named = new Set<string>();
  for (const op of last.ops) if ('prov' in op) named.add(op.prov);

  let changed = false;
  const provenance = doc.provenance.map((r) => {
    if (!named.has(r.id) || r.assertedBy !== LOCAL_ACTOR) return r;
    changed = true;
    return { ...r, assertedBy: actor };
  });
  const ops = last.ops.map((op): Op => {
    if ((op.type !== 'tombstone' && op.type !== 'revive') || op.by !== LOCAL_ACTOR) return op;
    changed = true;
    return { ...op, by: actor };
  });
  if (!changed) return doc;
  const batch: Batch = { ...last, ops };
  return { ...doc, provenance, batches: [...doc.batches.slice(0, -1), batch] };
}
