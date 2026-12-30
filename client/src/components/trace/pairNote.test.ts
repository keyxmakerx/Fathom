// #444 option A: a trace step at an HA pair names the pair and neither unit.
import { describe, expect, it } from 'vitest';

import { pairNote } from './TracePanel';

describe('the note on a step at an HA pair', () => {
  it('names both units as ones the step does not pick', () => {
    const note = pairNote(['bigip-a.example.net', 'bigip-b.example.net']);
    expect(note).toContain("Fathom doesn't record which unit is active");
    expect(note).toContain('not bigip-a.example.net or bigip-b.example.net');
    expect(note).toContain('through either unit');
  });

  it('words more than two units without "either"', () => {
    const note = pairNote(['a', 'b', 'c']);
    expect(note).toContain('not any of a, b, c');
    expect(note).not.toContain('either');
  });
});
