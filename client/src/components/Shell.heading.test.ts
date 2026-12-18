import { describe, expect, it } from 'vitest';

import { pageHeading } from './Shell';

describe('the screen reader heading (UI/UX audit 9)', () => {
  it('names the view the bar says is open', () => {
    expect(pageHeading('racks', 'diagram')).toBe('Diagram');
    expect(pageHeading('racks', 'canvas')).toBe('Canvas');
    expect(pageHeading('inventory', 'sheet')).toBe('Sheet');
  });
  it('falls back to the place', () => {
    expect(pageHeading('inventory', null)).toBe('Inventory');
    expect(pageHeading('racks', null)).toBe('Canvas');
  });
});
