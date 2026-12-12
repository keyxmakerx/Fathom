// A batch label is refused by the engine past 60 UTF-8 bytes (`crates/fathom-graph/src/op.rs`'s
// `LABEL_MAX_BYTES`, mirrored: it is not on the wire or in the schema). Labels are often built from
// what people typed (a network's, a room's or a plan's name), so every place that writes one goes
// through `batchLabel`: `withBatch` for a new batch, and the folds that rename one.

export const LABEL_MAX_BYTES = 60;

/** Cut `s` at `maxBytes` UTF-8 bytes, on a character boundary, never mid-codepoint. */
export function truncateUtf8(s: string, maxBytes: number = LABEL_MAX_BYTES): string {
  const encoder = new TextEncoder();
  // Every UTF-16 unit is at least one byte, so nothing past `maxBytes` units can fit.
  let end = Math.min(s.length, maxBytes);
  while (end > 0 && encoder.encode(s.slice(0, end)).length > maxBytes) {
    end -= 1;
  }
  // Never leave half of a surrogate pair.
  const last = end > 0 ? s.charCodeAt(end - 1) : 0;
  if (last >= 0xd800 && last <= 0xdbff) end -= 1;
  return s.slice(0, end);
}

/** The label a batch is stored with: within the engine's bound, whatever text went into it. */
export function batchLabel(text: string): string {
  return truncateUtf8(text);
}
