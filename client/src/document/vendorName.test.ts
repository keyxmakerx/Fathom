import { describe, expect, it } from 'vitest';

import { vendorName } from './vendorName';

describe('vendorName', () => {
  it('writes known vendors as they write themselves', () => {
    expect(vendorName('ubiquiti')).toBe('Ubiquiti');
    expect(vendorName('tplink')).toBe('TP-Link');
    expect(vendorName('homeassistant')).toBe('Home Assistant');
    expect(vendorName('ikoolcore')).toBe('iKoolCore');
  });
  it('raises the first letter of anything else, and leaves empty empty', () => {
    expect(vendorName('acme')).toBe('Acme');
    expect(vendorName('')).toBe('');
  });
});
