import { describe, expect, it } from 'vitest';

import { jsonBody } from './jsonBody';

describe('jsonBody', () => {
  it('reads JSON and names the answer that was not', () => {
    expect(jsonBody(new TextEncoder().encode('{"a":1}'), 'tag')).toEqual({ a: 1 });
    expect(() => jsonBody(new TextEncoder().encode('<html>'), 'tag')).toThrow('malformed tag response: body is not JSON');
  });
});
