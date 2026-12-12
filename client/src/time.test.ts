import { describe, expect, it } from 'vitest';

import { ago, daysAgo } from './time';

describe('how long ago', () => {
  it('counts seconds the way a person reads them', () => {
    expect(ago(null)).toBe('never');
    expect(ago(1000, 1030)).toBe('just now');
    expect(ago(0, 600)).toBe('10 min ago');
    expect(ago(0, 3 * 3600)).toBe('3 hours ago');
    expect(ago(0, 4 * 86400)).toBe('4 days ago');
    expect(ago(100, 50)).toBe('just now');
  });

  it('counts milliseconds to the day', () => {
    const day = 86_400_000;
    expect(daysAgo(0, day / 2)).toBe('today');
    expect(daysAgo(0, day)).toBe('yesterday');
    expect(daysAgo(0, 10 * day)).toBe('10 days ago');
    expect(daysAgo(0, 90 * day)).toBe('3 months ago');
    expect(daysAgo(0, 800 * day)).toBe('2 years ago');
  });
});
