import { describe, expect, it } from 'vitest';

import { addressesOf, bareAddress, parseSources } from './linkSources';

describe('the addresses a link may be fetched from', () => {
  it('takes the address out of a management address and drops what is not one', () => {
    expect(bareAddress('10.0.0.5/24')).toBe('10.0.0.5');
    expect(bareAddress(' 2001:db8::7 ')).toBe('2001:db8::7');
    expect(bareAddress('')).toBe('');
    expect(bareAddress('sw1.example.com')).toBe('');
    expect(addressesOf(['10.0.0.5', '10.0.0.5/24', '', 'host', '10.0.0.6'])).toEqual(['10.0.0.5', '10.0.0.6']);
  });

  it('reads a list typed with commas, spaces or lines', () => {
    expect(parseSources('10.0.0.5, 10.1.0.0/24\n2001:db8::7')).toEqual({ list: ['10.0.0.5', '10.1.0.0/24', '2001:db8::7'] });
    expect(parseSources('10.0.0.5 10.0.0.5')).toEqual({ list: ['10.0.0.5'] });
  });

  it('refuses an empty list, a name, a bad address and a range that is no limit', () => {
    for (const bad of ['', '  ', 'sw1.example.com', '300.1.1.1', '10.0.0.0/33', '0.0.0.0/0', '10.0.0.0/15', '0.0.0.0/1', '2001:db8::/47', '::ffff:10.0.0.5']) {
      expect('problem' in parseSources(bad), bad).toBe(true);
    }
    expect(parseSources('10.0.0.0/16')).toEqual({ list: ['10.0.0.0/16'] });
    expect(parseSources('2001:db8:1::/48')).toEqual({ list: ['2001:db8:1::/48'] });
  });

  it('keeps to 64 entries', () => {
    const many = Array.from({ length: 65 }, (_, i) => `10.0.0.${i}`).join(',');
    expect('problem' in parseSources(many)).toBe(true);
  });
});
