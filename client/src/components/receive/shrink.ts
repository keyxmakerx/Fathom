// A phone photo made small enough to keep (ADR-0094 decision 11; VER-5). A box label reads fine at
// 1600 pixels on the long side, and the server takes at most 1 MB. Drawing the picture again on a
// canvas and saving it as JPEG also drops everything the camera wrote beside the pixels (EXIF: where
// the phone was, its make, the time), because a canvas carries only pixels. So a kept photo says
// nothing about where it was taken beyond what the person chose as "where".

import { MAX_PHOTO_BYTES } from '../../api/unsorted';
import { sniffFile } from '../docs/sniff';

export const LONG_SIDE = 1600;
const QUALITIES = [0.85, 0.7, 0.55, 0.4];

export type Shrunk = { bytes: Uint8Array } | { refused: string };

/** The size to draw at: the long side at most `LONG_SIDE`, never larger than the picture. */
export function fitWithin(width: number, height: number, longSide = LONG_SIDE): { width: number; height: number } {
  const long = Math.max(width, height);
  if (long <= longSide || long === 0) return { width, height };
  const k = longSide / long;
  return { width: Math.max(1, Math.round(width * k)), height: Math.max(1, Math.round(height * k)) };
}

/** Draws `file` again as a JPEG under 1 MB. Refuses anything that is not a picture. */
export async function shrinkPhoto(file: Blob): Promise<Shrunk> {
  const raw = new Uint8Array(await file.arrayBuffer());
  if (sniffFile(raw) !== 'image') return { refused: 'That is not a picture Fathom can keep (PNG, JPEG, GIF or WebP).' };
  if (typeof createImageBitmap !== 'function' || typeof document === 'undefined') {
    return { refused: 'This browser cannot make the photo smaller, so it was not kept.' };
  }
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file);
  } catch {
    return { refused: 'That picture could not be read.' };
  }
  const size = fitWithin(bitmap.width, bitmap.height);
  const canvas = document.createElement('canvas');
  canvas.width = size.width;
  canvas.height = size.height;
  const ctx = canvas.getContext('2d');
  if (!ctx) return { refused: 'This browser cannot make the photo smaller, so it was not kept.' };
  ctx.drawImage(bitmap, 0, 0, size.width, size.height);
  bitmap.close();
  for (const q of QUALITIES) {
    const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, 'image/jpeg', q));
    if (!blob) break;
    const bytes = new Uint8Array(await blob.arrayBuffer());
    if (bytes.length <= MAX_PHOTO_BYTES) return { bytes };
  }
  return { refused: 'That photo is still over 1 MB once made smaller, so it was not kept.' };
}
