// Two texts compared line by line (#59, a doc's history): which lines only the older has, which only the newer, and
// which both keep. A longest-common-subsequence walk over lines; texts are capped by `MAX_BODY`, and past
// `MAX_CELLS` the table would cost a viewer's tab, so the middle is said as changed wholesale instead.

export type DiffLine = { kind: 'same' | 'gone' | 'added'; text: string };

const MAX_CELLS = 4_000_000;

export function diffLines(older: string, newer: string): DiffLine[] {
  const a = older.split('\n');
  const b = newer.split('\n');
  // Lines both ends share are kept out of the table.
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head += 1;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail += 1;
  const am = a.slice(head, a.length - tail);
  const bm = b.slice(head, b.length - tail);
  const out: DiffLine[] = a.slice(0, head).map((text) => ({ kind: 'same' as const, text }));
  if ((am.length + 1) * (bm.length + 1) > MAX_CELLS) {
    out.push(...am.map((text) => ({ kind: 'gone' as const, text })), ...bm.map((text) => ({ kind: 'added' as const, text })));
  } else {
    const w = bm.length + 1;
    const len = new Uint32Array((am.length + 1) * w);
    for (let i = am.length - 1; i >= 0; i -= 1)
      for (let j = bm.length - 1; j >= 0; j -= 1)
        len[i * w + j] = am[i] === bm[j] ? len[(i + 1) * w + j + 1]! + 1 : Math.max(len[(i + 1) * w + j]!, len[i * w + j + 1]!);
    let i = 0;
    let j = 0;
    while (i < am.length && j < bm.length) {
      if (am[i] === bm[j]) {
        out.push({ kind: 'same', text: am[i]! });
        i += 1;
        j += 1;
      } else if (len[(i + 1) * w + j]! >= len[i * w + j + 1]!) out.push({ kind: 'gone', text: am[i++]! });
      else out.push({ kind: 'added', text: bm[j++]! });
    }
    while (i < am.length) out.push({ kind: 'gone', text: am[i++]! });
    while (j < bm.length) out.push({ kind: 'added', text: bm[j++]! });
  }
  out.push(...a.slice(a.length - tail).map((text) => ({ kind: 'same' as const, text })));
  return out;
}
