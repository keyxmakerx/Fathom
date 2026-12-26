import { describe, expect, it } from 'vitest';

import { pressPrint, readThenPrint } from './latestPress';

/** A read that answers when told to. */
function slow(value: string): { read: () => Promise<string>; answer: () => void } {
  let resolve: (v: string) => void = () => {};
  const read = new Promise<string>((r) => (resolve = r));
  return { read: () => read, answer: () => resolve(value) };
}

describe('pressing Print again before a document is read', () => {
  it('opens a document read with nothing pressed meanwhile', async () => {
    const opened: string[] = [];
    const slip = slow('slip');
    const done = readThenPrint(slip.read, (v) => opened.push(v));
    slip.answer();
    await done;
    expect(opened).toEqual(['slip']);
  });

  it('does not open it over one pressed since', async () => {
    const opened: string[] = [];
    const slip = slow('slip');
    const done = readThenPrint(slip.read, (v) => opened.push(v));
    pressPrint();
    slip.answer();
    await done;
    expect(opened).toEqual([]);
  });

  it('opens only the last of two, whichever answers first', async () => {
    for (const lastAnswersFirst of [true, false]) {
      const opened: string[] = [];
      const [first, last] = [slow('first'), slow('last')];
      const both = [readThenPrint(first.read, (v) => opened.push(v)), readThenPrint(last.read, (v) => opened.push(v))];
      for (const s of lastAnswersFirst ? [last, first] : [first, last]) s.answer();
      await Promise.all(both);
      expect(opened).toEqual(['last']);
    }
  });
});
