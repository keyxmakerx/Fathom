import { describe, expect, it } from 'vitest';

import { fromBase64, fromBase64Url, toBase64, toBase64Url } from './bytes';

describe('the one base64', () => {
  const bytes = Uint8Array.from({ length: 70_000 }, (_, i) => (i * 7) % 256);

  it('round-trips, including more bytes than one argument list holds', () => {
    expect(fromBase64(toBase64(bytes))).toEqual(bytes);
    expect(fromBase64Url(toBase64Url(bytes))).toEqual(bytes);
  });

  it('writes base64url with no padding and no + or /', () => {
    const text = toBase64Url(new Uint8Array([0xfb, 0xff, 0xfe]));
    expect(text).toBe('-__-');
    expect(toBase64Url(new Uint8Array([1]))).toBe('AQ');
    expect(fromBase64Url('AQ')).toEqual(new Uint8Array([1]));
  });

  it('refuses standard base64 where base64url is asked for, and text that is not base64', () => {
    expect(() => fromBase64Url('+//+')).toThrow();
    expect(() => fromBase64('not base64!')).toThrow();
  });
});
