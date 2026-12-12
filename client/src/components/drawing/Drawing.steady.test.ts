// The drawing's hooks keep what they hand React Flow and the node builder steady across renders: a fresh cache or a
// handler with a new identity redraws every node, which at 2,100 devices costs seconds (#72). React's hooks run here
// on a small stand-in that keeps each hook's slot from one render to the next, as React does for one component.
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const slots: unknown[] = [];
const effects: (() => void)[] = [];
let at = 0;

vi.mock('react', async (importOriginal) => {
  const react = await importOriginal<typeof import('react')>();
  const slot = <T>(make: () => T): T => {
    const i = at++;
    if (!(i in slots)) slots[i] = make();
    return slots[i] as T;
  };
  return {
    ...react,
    useState: <T>(init: T | (() => T)) => [slot(() => (typeof init === 'function' ? (init as () => T)() : init)), () => {}],
    useRef: <T>(init: T) => slot(() => ({ current: init })),
    useLayoutEffect: (fn: () => void) => {
      at++;
      effects.push(fn);
    },
  };
});

const { useDrawingNodeCaches } = await import('./useDrawingNodeCaches');
const { useSteadyHandlers } = await import('./useSteady');

/** One render of a component that calls `hook`: its slots are the last render's, and its layout effects run after. */
function render<T>(hook: () => T): T {
  at = 0;
  const out = hook();
  for (const fn of effects.splice(0)) fn();
  return out;
}

beforeEach(() => {
  slots.length = 0;
  effects.length = 0;
});

describe('useDrawingNodeCaches', () => {
  it('hands back the same caches on every render', () => {
    const first = render(useDrawingNodeCaches);
    const second = render(useDrawingNodeCaches);
    expect(second).toBe(first);
    expect(second.nodes).toBe(first.nodes);
    expect(second.portSheath).toBe(first.portSheath);
  });
});

describe('useSteadyHandlers', () => {
  it('keeps each handler under one identity, calling the latest one given', () => {
    const seen: string[] = [];
    const first = render(() => useSteadyHandlers({ onNodeClick: (id: string) => seen.push(`one ${id}`) }));
    const second = render(() => useSteadyHandlers({ onNodeClick: (id: string) => seen.push(`two ${id}`) }));
    expect(second).toBe(first);
    expect(second.onNodeClick).toBe(first.onNodeClick);
    first.onNodeClick('a');
    expect(seen).toEqual(['two a']);
  });
});

const DRAWING = readFileSync(fileURLToPath(new URL('./Drawing.tsx', import.meta.url)), 'utf8');

/** The source between `open` and its matching close bracket, comments removed. */
function bracketed(source: string, start: number, open: string, close: string): string {
  let depth = 0;
  for (let i = source.indexOf(open, start); i < source.length; i += 1) {
    if (source[i] === open) depth += 1;
    else if (source[i] === close && --depth === 0) return source.slice(source.indexOf(open, start), i + 1);
  }
  return '';
}

/** Every handler Drawing.tsx gives the node builder or `<ReactFlow>` that would get a new identity each render. */
function unsteadyHandlers(source: string): string[] {
  const code = source.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');
  const found: string[] = [];
  // The node builder's inputs: a value written inline there is new on every render, and so is every node it reaches.
  const call = code.indexOf('buildDrawingNodes(');
  if (call < 0) found.push('buildDrawingNodes is not called');
  else {
    const inputs = bracketed(code, call, '{', '}');
    for (const m of inputs.matchAll(/^\s*(\w+)\s*:\s*(.*)$/gm)) {
      if (/=>|\bfunction\b/.test(m[2]!)) found.push(`buildDrawingNodes: ${m[1]}`);
    }
  }
  // `<ReactFlow>`'s handlers: React Flow hands them to every node, so each is one of `useSteadyHandlers`'.
  const flow = code.indexOf('<ReactFlow');
  if (flow < 0) found.push('<ReactFlow> is not drawn');
  else {
    const tag = code.slice(flow, code.indexOf('\n      >', flow));
    for (const m of tag.matchAll(/\b(on[A-Z]\w*|isValidConnection)=\{([^}]*)/g)) {
      if (!/^flow\.\w+$/.test(m[2]!.trim())) found.push(`<ReactFlow> ${m[1]}`);
    }
  }
  return found;
}

describe('Drawing.tsx gives the node builder and React Flow only steady handlers', () => {
  it('passes no inline handler to either', () => {
    expect(unsteadyHandlers(DRAWING)).toEqual([]);
  });

  it('catches an inline handler given to the node builder', () => {
    const broken = DRAWING.replace(/\n(\s*)handleSelectPort,\n/, '\n$1handleSelectPort: (id: string) => handleSelectPort(id),\n');
    expect(broken).not.toBe(DRAWING);
    expect(unsteadyHandlers(broken)).toContain('buildDrawingNodes: handleSelectPort');
  });

  it('catches an inline handler given to React Flow', () => {
    const broken = DRAWING.replace('onNodeClick={flow.onNodeClick}', 'onNodeClick={(e, n) => flow.onNodeClick(e, n)}');
    expect(broken).not.toBe(DRAWING);
    expect(unsteadyHandlers(broken)).toContain('<ReactFlow> onNodeClick');
  });
});

describe('useCacheFor', () => {
  it('keeps its map while the keys hold, and starts empty when one changes', async () => {
    const { useCacheFor } = await import('./useSteady');
    const a = {};
    const first = render(() => useCacheFor<number>([a, 1]));
    first.set('x', 1);
    expect(render(() => useCacheFor<number>([a, 1]))).toBe(first);
    const next = render(() => useCacheFor<number>([{}, 1]));
    expect(next).not.toBe(first);
    expect(next.size).toBe(0);
  });
});
