// Steward › Stored pictures (2026-12-25): how many pictures saved before the server cleaned them
// still carry metadata. `GET /organisations/{organisation}/pictures/count`, and `.../count/{after}`
// to go on from the design a stopped-short answer names (`crates/fathom-server/src/picture_count.rs`).
// Read-only; a Steward of the whole organisation.

import { bool, int, jsonObject, optStr } from './json';
import { signedFetch } from './signedFetch';

const WHAT = 'picture count';

export interface PictureCount {
  designsChecked: number;
  /** Designs the person holds no Read on: their files were not opened. */
  designsNotReadable: number;
  /** Pictures looked at: clean, with metadata, or not cleanable. */
  pictures: number;
  withMetadata: number;
  designsWithMetadata: number;
  /** Pictures the cleaner refuses, left as they are. */
  cannotClean: number;
  /** SVG files stored as text before SVG was refused. */
  svgText: number;
  /** Of `withMetadata`, those in designs the person cannot Draw on. */
  noDraw: number;
  /** Files that would not open. */
  unreadable: number;
}

/** One request's answer: the numbers, and whether it stopped short and where to go on from. */
export interface PictureCountPart extends PictureCount {
  stoppedShort: boolean;
  nextAfter: string | null;
}

export const NONE_COUNTED: PictureCount = {
  designsChecked: 0,
  designsNotReadable: 0,
  pictures: 0,
  withMetadata: 0,
  designsWithMetadata: 0,
  cannotClean: 0,
  svgText: 0,
  noDraw: 0,
  unreadable: 0,
};

export function parsePictureCount(bytes: Uint8Array): PictureCountPart {
  const r = jsonObject(bytes, WHAT);
  return {
    designsChecked: int(r, 'designs_checked', WHAT),
    designsNotReadable: int(r, 'designs_not_readable', WHAT),
    pictures: int(r, 'pictures', WHAT),
    withMetadata: int(r, 'with_metadata', WHAT),
    designsWithMetadata: int(r, 'designs_with_metadata', WHAT),
    cannotClean: int(r, 'cannot_clean', WHAT),
    svgText: int(r, 'svg_text', WHAT),
    noDraw: int(r, 'no_draw', WHAT),
    unreadable: int(r, 'unreadable', WHAT),
    stoppedShort: bool(r, 'stopped_short', WHAT),
    nextAfter: optStr(r, 'next_after', WHAT),
  };
}

/** The numbers of two answers added together. */
export function addCounts(a: PictureCount, b: PictureCount): PictureCount {
  return {
    designsChecked: a.designsChecked + b.designsChecked,
    designsNotReadable: a.designsNotReadable + b.designsNotReadable,
    pictures: a.pictures + b.pictures,
    withMetadata: a.withMetadata + b.withMetadata,
    designsWithMetadata: a.designsWithMetadata + b.designsWithMetadata,
    cannotClean: a.cannotClean + b.cannotClean,
    svgText: a.svgText + b.svgText,
    noDraw: a.noDraw + b.noDraw,
    unreadable: a.unreadable + b.unreadable,
  };
}

/** The most requests one count makes: each does at least one design, so this is a ceiling on designs. */
export const MOST_REQUESTS = 5000;

/**
 * Count the whole organisation: ask, and while an answer says it stopped short, ask again from the design it
 * names, adding the numbers up. `onProgress` is told the running total after each answer. Cannot be left running
 * by mistake: it stops at [`MOST_REQUESTS`] and says so rather than loop.
 */
export async function countStoredPictures(
  organisationId: string,
  onProgress: (soFar: PictureCount) => void = () => undefined,
): Promise<PictureCount> {
  const base = `/organisations/${encodeURIComponent(organisationId)}/pictures/count`;
  let total = NONE_COUNTED;
  let path = base;
  for (let asked = 0; asked < MOST_REQUESTS; asked++) {
    const part = parsePictureCount(await signedFetch('GET', path));
    total = addCounts(total, part);
    onProgress(total);
    if (!part.stoppedShort || part.nextAfter === null) return total;
    path = `${base}/${encodeURIComponent(part.nextAfter)}`;
  }
  throw new Error('The count did not finish; it stopped after a very long run. Try again.');
}
