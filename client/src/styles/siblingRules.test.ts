// Drawing at scale (#72): a sibling rule whose right-hand side is `*` (`.x > * + *`, `~ *`) makes Chrome restyle a
// parent's whole subtree whenever a child is added or removed. React Flow adds and removes devices on almost every
// wheel tick at estate size, so one such rule anywhere restyled every device on the canvas a tick (traced on LON1,
// about 3,200 elements against 1,380 without). Write `> :where(:not(:first-child))` instead: same elements, same
// specificity, and only the neighbours restyle.
import { describe, expect, it } from 'vitest';

/** Every style sheet under `src`, by path, as text. */
const SHEETS = import.meta.glob('../**/*.css', { query: '?raw', import: 'default', eager: true }) as Record<string, string>;

/** Selectors with a universal compound straight after `+` or `~`, comments left out. */
function universalSiblings(css: string): string[] {
  const bare = css.replace(/\/\*[\s\S]*?\*\//g, '');
  return [...bare.matchAll(/[^{}]*[+~]\s*(?::where\(|:is\()?\*(?![\w-])[^{}]*\{/g)].map((m) => m[0].trim());
}

describe('sibling rules (#72)', () => {
  it('finds the pattern it guards against', () => {
    expect(universalSiblings('.a > * + * { margin: 0 }')).toHaveLength(1);
    expect(universalSiblings(':where(.g) > :where(* + *) { b: 0 }')).toHaveLength(1);
    expect(universalSiblings('.a ~ * { b: 0 }')).toHaveLength(1);
    expect(universalSiblings('.a > :where(:not(:first-child)) { b: 0 }')).toEqual([]);
    expect(universalSiblings('.a + .b { b: 0 }')).toEqual([]);
    expect(universalSiblings('.a { width: calc(1px + 2px * 3) }')).toEqual([]);
  });

  it('no style sheet has a sibling rule whose right-hand side is every element', () => {
    expect(Object.keys(SHEETS).length).toBeGreaterThan(20);
    const found = Object.entries(SHEETS).flatMap(([path, css]) => universalSiblings(css).map((s) => `${path}: ${s}`));
    expect(found).toEqual([]);
  });
});
