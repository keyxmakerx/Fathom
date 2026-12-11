// The canonical reader decodes plain characters a run at a time, and compares and writes keys without encoding
// them where it need not (#72). These check each against the character-at-a-time code it replaced, on random input:
// the same string, or the same refusal at the same byte.
import { describe, expect, it } from 'vitest';

import { CanonParseException, parseCanonical, toCanonicalBytes } from './canon';

const decoder = new TextDecoder('utf-8', { fatal: true });
const encoder = new TextEncoder();

function utf8Width(b: number): number | undefined {
  if (b <= 0x7f) return 1;
  if (b >= 0xc2 && b <= 0xdf) return 2;
  if (b >= 0xe0 && b <= 0xef) return 3;
  if (b >= 0xf0 && b <= 0xf4) return 4;
  return undefined;
}

/** The reader's string, one character at a time, as it was: the string, or the refusal and its byte. */
function oldString(bytes: Uint8Array): string | { reason: string; offset: number } {
  let at = 1;
  let out = '';
  const refuse = (reason: string, offset = at) => ({ reason, offset });
  for (;;) {
    const b = bytes[at];
    if (b === undefined) return refuse('unexpected-byte');
    if (b === 0x22) return at + 1 === bytes.length - 1 && bytes[at + 1] === 0x0a ? out : refuse('other');
    if (b === 0x5c) {
      const start = at;
      const e = bytes[at + 1];
      const simple: Record<number, string> = { 0x22: '"', 0x5c: '\\', 0x6e: '\n', 0x72: '\r', 0x74: '\t', 0x62: '\b', 0x66: '\f' };
      if (e !== undefined && e in simple) {
        out += simple[e];
        at += 2;
        continue;
      }
      return refuse(e === 0x75 ? 'other' : 'non-minimal-escape', start);
    }
    if (b < 0x20) return refuse('raw-control');
    const width = utf8Width(b);
    if (width === undefined || at + width > bytes.length) return refuse('utf8');
    try {
      out += decoder.decode(bytes.subarray(at, at + width));
    } catch {
      return refuse('utf8');
    }
    at += width;
  }
}

function newString(bytes: Uint8Array): string | { reason: string; offset: number } {
  try {
    return parseCanonical(bytes) as string;
  } catch (e) {
    if (e instanceof CanonParseException) return { reason: e.detail.reason, offset: e.detail.offset };
    throw e;
  }
}

/** A seeded generator, so a failure names an input that can be run again. */
function random(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (s * 1664525 + 1013904223) >>> 0;
    return s / 2 ** 32;
  };
}

// Bytes weighted towards what a design holds and towards the edges of UTF-8.
const PICKS = [0x41, 0x7a, 0x20, 0x2d, 0x3a, 0x5c, 0x6e, 0x22, 0x0a, 0x01, 0x7f, 0x80, 0xbf, 0xc2, 0xc3, 0xdf, 0xe0, 0xe2, 0xed, 0xef, 0xf0, 0xf4, 0xf5, 0xa0, 0x9f, 0x90];

describe('the canonical reader decodes strings a run at a time', () => {
  it('reads every string, and refuses every byte, as the character-at-a-time reader did', () => {
    const next = random(72);
    for (let n = 0; n < 20_000; n += 1) {
      const len = Math.floor(next() * 12);
      const body = Array.from({ length: len }, () => (next() < 0.5 ? PICKS[Math.floor(next() * PICKS.length)]! : Math.floor(next() * 256)));
      const bytes = Uint8Array.from([0x22, ...body, 0x22, 0x0a]);
      const want = oldString(bytes);
      const got = newString(bytes);
      if (typeof want === 'object' && want.reason === 'other') continue; // a \u escape or a byte after the string
      expect({ input: [...bytes], got }).toEqual({ input: [...bytes], got: want });
    }
  });

  it('reads real text in all four widths', () => {
    for (const s of ['plain', 'ä ö ü', '€ and 中文', '𝄞 music', 'mixed a€𝄞ä\n"\\']) {
      expect(parseCanonical(toCanonicalBytes(s))).toBe(s);
    }
  });
});

/** Byte order, as the reader and writer used to compare keys. */
function bytesOrder(a: string, b: string): number {
  const ab = encoder.encode(a);
  const bb = encoder.encode(b);
  for (let i = 0; i < Math.min(ab.length, bb.length); i += 1) if (ab[i] !== bb[i]) return ab[i]! - bb[i]!;
  return ab.length - bb.length;
}

describe('keys are sorted in UTF-8 byte order', () => {
  it('sorts as byte order does, across the surrogates and the characters above them', () => {
    const chars = ['a', 'b', 'z', '~', 'é', '߿', 'ࠀ', '퟿', '', '￿', '\u{10000}', '\u{1f600}', '\u{10ffff}'];
    const next = random(7);
    for (let n = 0; n < 5_000; n += 1) {
      const keys = Array.from({ length: 6 }, () => Array.from({ length: 1 + Math.floor(next() * 3) }, () => chars[Math.floor(next() * chars.length)]).join(''));
      const object = Object.fromEntries(keys.map((k) => [k, 0]));
      const written = new TextDecoder().decode(toCanonicalBytes(object));
      const want = [...new Set(keys)].sort(bytesOrder);
      expect(Object.keys(JSON.parse(written) as object).sort(bytesOrder)).toEqual(want);
      expect(written).toBe(`{${want.map((k) => `${JSON.stringify(k)}:0`).join(',')}}\n`);
      expect(parseCanonical(encoder.encode(written))).toEqual(object);
    }
  });
});
