import { describe, expect, it } from 'vitest';
import { fromEditable, toEditable, tokenStep, tokenToCut } from './docTokens';

const A = 'device:01HZZZZZZZZZZZZZZZZZZZZZZZ';
const B = 'device:01JZZZZZZZZZZZZZZZZZZZZZZZ';
const names: Record<string, string> = { [A]: 'fw-01', [B]: 'fw-01', 'device:01KZZZZZZZZZZZZZZZZZZZZZZZ': 'core-sw1' };
const label = (id: string) => names[id] ?? 'a removed item';

describe('a doc edited by names (#460)', () => {
  it('shows a link as its name and a fact block as a named line, and reads back the stored text exactly', () => {
    const body = `See [[${A}]] first.\n\n[[facts device:01KZZZZZZZZZZZZZZZZZZZZZZZ]]\n[[facts:ports device:01KZZZZZZZZZZZZZZZZZZZZZZZ]]\n`;
    const e = toEditable(body, label);
    expect(e.text).toBe('See «fw-01» first.\n\n«Live facts: core-sw1»\n«Ports in use: core-sw1»\n');
    expect(fromEditable(e.text, e.tokens)).toBe(body);
  });

  it('keeps two different things with one name apart', () => {
    const body = `[[${A}]] and [[${B}]]`;
    const e = toEditable(body, label);
    expect(fromEditable(e.text, e.tokens)).toBe(body);
    expect(e.text.startsWith('«fw-01» and «fw-01')).toBe(true);
  });

  it('a token whose words were edited is the plain text it shows, and a rename never touches the stored id', () => {
    const e = toEditable(`[[${A}]]`, label);
    expect(fromEditable('«fw-0»', e.tokens)).toBe('«fw-0»');
    const renamed = toEditable(`[[${A}]]`, () => 'edge-fw');
    expect(renamed.text).toBe('«edge-fw»');
    expect(fromEditable(renamed.text, renamed.tokens)).toBe(`[[${A}]]`);
  });

  it('a token moved by cut and paste goes back to its id', () => {
    const e = toEditable(`[[${A}]] text`, label);
    expect(fromEditable('text «fw-01»', e.tokens)).toBe(`text [[${A}]]`);
  });

  it('Backspace and Delete next to a token take all of it; other keys are ordinary', () => {
    const t = 'ab «fw-01» cd';
    expect(tokenToCut(t, 10, 'Backspace')).toEqual({ from: 3, to: 10 });
    expect(tokenToCut(t, 3, 'Delete')).toEqual({ from: 3, to: 10 });
    expect(tokenToCut(t, 2, 'Backspace')).toBeNull();
    expect(tokenToCut(t, 2, 'Delete')).toBeNull();
  });

  it('an arrow steps over a token as one', () => {
    const t = 'ab «fw-01» cd';
    expect(tokenStep(t, 3, 'ArrowRight')).toBe(10);
    expect(tokenStep(t, 10, 'ArrowLeft')).toBe(3);
    expect(tokenStep(t, 1, 'ArrowRight')).toBeNull();
  });
});
