// ADR-0093: the pool members under a trace that ended on a virtual address. Render-to-string.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { TraceHop, TraceMember } from '../../engine/engine';
import { TraceMembers } from './TraceMembers';
import { VERDICT_WORDS } from './traceModel';

const hop = (n: number, kind: TraceHop['kind'], title: string, detail: string[]): TraceHop => ({ n, kind, title, detail, nodes: [], why: '', source: '', scope: '', policies: [], unplaced: [], unplacedWhy: '' });
const Hop = ({ hop: h }: { hop: TraceHop }) => createElement('li', { 'data-kind': h.kind }, `${h.title}: ${h.detail.join(' / ')}`);

const members: TraceMember[] = [
  {
    label: '10.50.0.21:443 · web-1',
    to: { stopped: '', hops: [hop(1, 'start', 'f5-dmz', ['from 10.50.0.5']), hop(2, 'end', 'web-1', ['holds 10.50.0.21'])] },
    back: { stopped: '', hops: [hop(1, 'start', 'web-1', ['from 10.50.0.21']), hop(2, 'end', 'f5-dmz', ['holds 10.50.0.5'])] },
    backNote: 'f5-dmz rewrites the source to its own address 10.50.0.5 (automap), so the server replies to f5-dmz.',
  },
  {
    label: '10.99.0.9:443',
    to: { stopped: 'no connected or static route covers 10.99.0.9', hops: [hop(1, 'stop', 'could not establish', ['no route'])] },
    back: { stopped: 'the walk to the member stopped, so the reply is not traced', hops: [] },
    backNote: '',
  },
];

const html = (m: TraceMember[]) => renderToStaticMarkup(createElement(TraceMembers, { members: m, from: 'f5-dmz', Hop, only: false }));

describe('pool members in the trace panel', () => {
  it('lists every member with its walk and its reply, and ranks none', () => {
    const out = html(members);
    expect(out).toContain('Pool members · 2');
    expect(out).toContain('10.50.0.21:443 · web-1');
    expect(out).toContain('the walk ends there');
    expect(out).toContain('could not establish');
    expect(out).toContain('Reply');
    expect(out).toContain('(automap)');
    expect(out.match(/data-testid="trace-member"/g)).toHaveLength(2);
    const text = out.replace(/<[^>]+>/g, ' ').toLowerCase();
    for (const w of VERDICT_WORDS) expect(text).not.toContain(w);
  });

  it('shows nothing when the walk did not end on a virtual address', () => {
    expect(html([])).toBe('');
  });
});
