// One read going into a count: classified against the design, posted to the server with its bucket,
// and nothing kept on this phone if the post fails (ADR-0094 decision 12). The server takes a
// `repeat` only with a node, so a repeat of something unmatched is said on screen and not posted.

import type { CountView, ScanBucket, ScanView } from '../../api/counts';
import type { Classified, Counter } from './classify';
import { isRefused, type CountsStore, type Refused } from './useCounts';

export interface RunRow {
  /** A key for the list; the scan's id once posted. */
  id: string;
  text: string;
  bucket: ScanBucket;
  node: string | null;
  words: string;
}

/** The keys `classify` reads as "already counted", from scans the count already holds. */
export function seenOf(scans: readonly Pick<ScanView, 'node' | 'read'>[]): Set<string> {
  const seen = new Set<string>();
  for (const s of scans) seen.add(s.node ?? `read:${s.read.trim().toLowerCase()}`);
  return seen;
}

export function tallyOf(scans: readonly Pick<ScanView, 'bucket'>[]): Record<ScanBucket, number> {
  const out: Record<ScanBucket, number> = { found: 0, elsewhere: 0, unknown: 0, repeat: 0 };
  for (const s of scans) out[s.bucket] += 1;
  return out;
}

export type ReadOutcome = { refused: string } | { row: RunRow; classified: Classified; posted: boolean };

/** Classifies `text` and posts it. `seen` is updated only when the post lands (or nothing needed posting). */
export async function postRead(store: CountsStore, counter: Counter, count: Pick<CountView, 'id'>, text: string, seen: Set<string>): Promise<ReadOutcome> {
  const read = text.trim();
  const classified = counter.classify(read, seen);
  const row: RunRow = { id: `${Date.now()}-${read}`, text: read, bucket: classified.bucket, node: classified.node, words: classified.words };
  if (classified.bucket === 'repeat' && classified.node === null) return { row, classified, posted: false };
  const made = await store.scan(count, { read, bucket: classified.bucket, ...(classified.node !== null ? { node: classified.node } : {}) });
  if (isRefused(made)) return { refused: (made as Refused).refused };
  seen.add(classified.key);
  return { row: { ...row, id: made.id }, classified, posted: true };
}
