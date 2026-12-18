import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { Explainer } from '../../api/learn';
import type { TraceHop, TraceResult } from '../../engine/engine';
import { LearnContext, type LearnApi } from '../learn/context';
import { focusedHops } from './fade';
import { TracePanel } from './TracePanel';
import { createTraceStore } from './traceStore';
import { VERDICT_WORDS } from './traceModel';
import { canStep, clampStep, learnWords, stepCanvas, stepExplainer, stepHeading, stepSubject, stepsOf, terseOf } from './traceSteps';
import type { Stepping, TraceController } from './useTraceController';

const hop = (over: Partial<TraceHop>): TraceHop => ({
  n: 1,
  kind: 'device',
  title: 'rtr-1',
  detail: [],
  nodes: [],
  why: '',
  source: '',
  scope: '',
  policies: [],
  unplaced: [],
  unplacedWhy: '',
  ...over,
});

const walk = (): TraceResult => ({
  from: 'device:L',
  to: '10.8.0.5',
  flow: '',
  stopped: '',
  members: [],
  hops: [
    hop({ n: 1, kind: 'start', title: 'laptop-12', detail: ['from 10.1.0.10'], why: 'Where the flow starts.', nodes: ['device:L'] }),
    hop({ n: 2, kind: 'cable', title: 'cable', detail: ['laptop-12 eth0 to access-sw ge-0/0/4'], why: 'The cable recorded between these two ports.', nodes: ['port:A', 'cable:C1', 'port:B'] }),
    hop({ n: 3, kind: 'switch', title: 'access-sw', detail: ['VLAN 20: in on ge-0/0/4, out on ge-0/0/24'], why: 'A switch carries a frame to the other ports in its VLAN.', nodes: ['device:S'] }),
    hop({
      n: 4,
      kind: 'device',
      title: 'srx-fw',
      scope: 'trust to untrust',
      detail: ['in on ge-0/0/1.0', '10.8.0.0/24 via 10.0.0.2', 'out on ge-0/0/2.0'],
      why: 'The longest matching prefix wins; a tie goes to the lower preference.',
      source: 'srx-fw config, line 41',
      nodes: ['device:F'],
    }),
    hop({ n: 5, kind: 'end', title: 'nas-01', detail: ['holds 10.8.0.5'], why: 'The address is one this device holds.', nodes: ['device:N'] }),
  ],
});

const pooled = (): TraceResult => ({
  ...walk(),
  hops: [walk().hops[0]!, hop({ n: 2, kind: 'pool', title: 'bigip-1 · vs-web 10.50.0.10:443', nodes: ['device:B'] })],
  members: [
    {
      label: '10.50.0.21:443 · web-1',
      to: { stopped: '', hops: [hop({ n: 1, kind: 'start', title: 'bigip-1' }), hop({ n: 2, kind: 'end', title: 'web-1' })] },
      back: { stopped: '', hops: [hop({ n: 1, kind: 'start', title: 'web-1' }), hop({ n: 2, kind: 'device', title: 'bigip-1' }), hop({ n: 3, kind: 'end', title: 'bigip-1' })] },
      backNote: 'bigip-1 rewrites the source to its own address 10.50.0.2 (automap), so the server replies to bigip-1, which sends the reply on to the client.',
    },
    { label: '10.50.0.22:443 · web-2', to: { stopped: 'no route to 10.50.0.22', hops: [hop({ n: 1, kind: 'start', title: 'bigip-1' })] }, back: { stopped: '', hops: [] }, backNote: '' },
  ],
});

const explainer = (subject: string, title: string, terse: string, reviewed = false): Explainer => ({
  id: `explain:concept:${subject}`,
  kind: 'concept',
  title,
  subject,
  platforms: ['*'],
  tab: 'learn note',
  terse,
  explained: null,
  teaching: null,
  breaksIfWrong: null,
  reviewedOn: null,
  reviewed,
  sources: [],
});

const EXPLAINERS = [
  explainer('basics.switch', 'Switch: joins the devices of one network and learns where each one is', 'Joins devices in the same network\n  and learns which port each one is behind.'),
  explainer('basics.router', 'Router: moves traffic between networks', 'Moves traffic between networks, choosing the next hop from its routing table.'),
  explainer('basics.firewall-zones', 'Firewall zones: policies between zones', 'Checks traffic between zones against its policies, in order.', true),
  explainer('basics.access-port', 'Access port: one device, one VLAN', 'An access port connects one device and puts it in one VLAN, with no tags.'),
  explainer('basics.trunk', 'Trunk: several VLANs on one cable', 'A trunk carries several VLANs on one cable; each frame is tagged with its VLAN.'),
];

describe('the steps', () => {
  it('are the trace’s own hops, in order', () => {
    const steps = stepsOf(walk(), null);
    expect(steps.map((s) => s.hop.n)).toEqual([1, 2, 3, 4, 5]);
    expect(steps.every((s) => s.leg === 'main' && s.member == null)).toBe(true);
    expect(steps[2]!.index).toBe(2);
  });

  it('go on into one pool member’s walk and then its reply', () => {
    const steps = stepsOf(pooled(), 0);
    expect(steps.map((s) => `${s.leg}:${s.hop.title}`)).toEqual(['main:laptop-12', 'main:bigip-1 · vs-web 10.50.0.10:443', 'to:bigip-1', 'to:web-1', 'back:web-1', 'back:bigip-1', 'back:bigip-1']);
    expect(steps[4]!.index).toBe(0);
    expect(steps[4]!.walk).toHaveLength(3);
  });

  it('are offered only where there is more than one hop, or a pool', () => {
    expect(canStep(walk())).toBe(true);
    expect(canStep({ ...walk(), hops: [walk().hops[0]!] })).toBe(false);
    expect(canStep({ ...pooled(), hops: [pooled().hops[1]!] })).toBe(true);
    expect(canStep(null)).toBe(false);
  });

  it('keep their place inside a walk a live edit shortened, and drop a member that is gone', () => {
    expect(clampStep(walk(), { member: null, position: 9 })).toEqual({ member: null, position: 4 });
    expect(clampStep(walk(), { member: null, position: -2 })).toEqual({ member: null, position: 0 });
    expect(clampStep(pooled(), { member: 0, position: 5 })).toEqual({ member: 0, position: 5 });
    expect(clampStep(pooled(), { member: 7, position: 5 })).toEqual({ member: null, position: 1 });
  });
});

describe('what the canvas draws for a step', () => {
  it('is the trace lit up to the step, with that hop framed', () => {
    const r = walk();
    const c = stepCanvas(r, stepsOf(r, null)[2]!);
    expect(c.result).toBe(r);
    expect(c.revealed).toBe(3);
    expect(c.focus).toBe(2);
    expect(focusedHops(c.result, c.focus).hops.map((h) => h.n)).toEqual([3]);
    expect(focusedHops(r, null).hops).toHaveLength(5);
    expect(focusedHops(r, 40).hops).toHaveLength(5);
  });

  it('is the member’s own walk while one is stepped through', () => {
    const r = pooled();
    const c = stepCanvas(r, stepsOf(r, 0)[5]!);
    expect(c.result.hops.map((h) => h.title)).toEqual(['web-1', 'bigip-1', 'bigip-1']);
    expect(c.revealed).toBe(2);
    expect(c.focus).toBe(1);
    expect(c.result.from).toBe(r.from);
  });
});

describe('the heading over the card', () => {
  it('counts the hops of the walk it is on, and names a member’s leg', () => {
    const r = pooled();
    const steps = stepsOf(r, 0);
    expect(stepHeading(walk(), stepsOf(walk(), null)[1]!)).toBe('Hop 2 of 5');
    expect(stepHeading(r, steps[3]!)).toBe('10.50.0.21:443 · web-1 · the walk to it · hop 2 of 2');
    expect(stepHeading(r, steps[4]!)).toBe('10.50.0.21:443 · web-1 · the reply · hop 1 of 3');
  });

  it('calls a stop where the walk stops, and leaves it out of the count', () => {
    const r = { ...walk(), stopped: 'no cable', hops: [...walk().hops.slice(0, 3), hop({ n: 0, kind: 'stop', title: 'could not establish' })] };
    const steps = stepsOf(r, null);
    expect(stepHeading(r, steps[3]!)).toBe('Where the walk stops');
    expect(stepHeading(r, steps[2]!)).toBe('Hop 3 of 3');
  });
});

describe('the explainer a hop links', () => {
  const modes = new Map<string, 'trunk' | 'access'>([
    ['cable:C1', 'access'],
    ['cable:T1', 'trunk'],
  ]);

  it('follows what the device does at that hop', () => {
    const [start, cable, sw, fw, end] = walk().hops;
    expect(stepSubject(start!, modes)).toBe('trace.start');
    expect(stepSubject(cable!, modes)).toBe('basics.access-port');
    expect(stepSubject({ ...cable!, nodes: ['port:A', 'cable:T1', 'port:B'] }, modes)).toBe('basics.trunk');
    expect(stepSubject({ ...cable!, nodes: ['cable:none'] }, modes)).toBeNull();
    expect(stepSubject(sw!, modes)).toBe('basics.switch');
    expect(stepSubject(fw!, modes)).toBe('basics.firewall-zones');
    expect(stepSubject({ ...fw!, scope: '' }, modes)).toBe('basics.router');
    expect(stepSubject(hop({ kind: 'tunnel' }), modes)).toBe('ipsec.phase-split');
    expect(stepSubject(end!, modes)).toBe('trace.end');
    expect(stepSubject(hop({ kind: 'stop' }), modes)).toBe('trace.stop');
    expect(stepSubject(hop({ kind: 'pool' }), modes)).toBe('trace.lb-pool');
    expect(stepSubject({ ...cable!, title: 'patch panel', nodes: ['port:P1', 'port:P2'] }, modes)).toBe('trace.patch-panel');
  });

  it('is found among those loaded, or none', () => {
    const sw = walk().hops[2]!;
    expect(stepExplainer(sw, modes, EXPLAINERS)?.id).toBe('explain:concept:basics.switch');
    expect(stepExplainer(sw, modes, [])).toBeNull();
  });

  it('is offered in words from its own title, and its one line on one line', () => {
    expect(learnWords(EXPLAINERS[0]!)).toBe('Learn: Switch');
    expect(terseOf(EXPLAINERS[0]!)).toBe('Joins devices in the same network and learns which port each one is behind.');
  });
});

describe('the step card', () => {
  const stepping = (r: TraceResult, member: number | null, position: number): Stepping => {
    const steps = stepsOf(r, member);
    return { steps, at: { member, position }, step: steps[position]!, modes: new Map([['cable:C1', 'access' as const]]) };
  };
  const controller = (r: TraceResult, s: Stepping | null): TraceController => ({
    open: true,
    pending: false,
    store: createTraceStore(),
    from: { deviceId: 'device:L', label: 'laptop-12' },
    query: 'nas-01',
    target: { deviceId: 'device:N', label: 'nas-01' },
    flowText: '',
    flowBad: false,
    suggestions: [],
    result: r,
    error: '',
    openFrom: () => {},
    openBetween: () => {},
    ask: () => {},
    openWith: () => {},
    close: () => {},
    setQuery: () => {},
    pick: () => {},
    setFlowText: () => {},
    replay: () => {},
    stepping: s,
    startSteps: () => {},
    nextStep: () => {},
    backStep: () => {},
    walkMember: () => {},
    stopSteps: () => {},
  });
  const learn: LearnApi = { status: 'ready', explainers: EXPLAINERS, openExplainer: () => {}, openLibrary: () => {}, platformOf: () => '' };
  const html = (c: TraceController) => renderToStaticMarkup(createElement(LearnContext.Provider, { value: learn }, createElement(TracePanel, { controller: c })));

  it('is offered as Step through beside the hops', () => {
    const out = html(controller(walk(), null));
    expect(out).toContain('Step through');
    expect(out).toContain('data-testid="trace-hops"');
    expect(out).not.toContain('data-testid="trace-steps"');
  });

  it('shows one hop: what the engine read, its reason written out, and the explainer with its review mark', () => {
    const out = html(controller(walk(), stepping(walk(), null, 2)));
    expect(out).toContain('data-testid="trace-steps"');
    expect(out).not.toContain('data-testid="trace-hops"');
    expect(out).toContain('Hop 3 of 5');
    expect(out).toContain('20: in on ge-0/0/4, out on ge-0/0/24');
    expect(out).toContain('data-testid="trace-step-why"');
    expect(out).toContain('to the other ports in its');
    expect(out).toContain('Joins devices in the same network and learns which port each one is behind.');
    expect(out).toContain('Learn: Switch ›');
    expect(out).toContain('Unreviewed');
    expect(out).not.toContain('laptop-12 eth0 to access-sw');
    expect(out).not.toContain('>Why?<');
    expect(out).not.toContain('Step through</button>');
  });

  it('leaves the review mark off an explainer a named person has checked', () => {
    const out = html(controller(walk(), stepping(walk(), null, 3)));
    expect(out).toContain('Learn: Firewall zones ›');
    expect(out).toContain('Source: srx-fw config, line 41');
    expect(out).not.toContain('Unreviewed');
  });

  it('has no Back on the first hop, and Done in place of Next on the last, with where the walk ends', () => {
    const first = html(controller(walk(), stepping(walk(), null, 0)));
    expect(first).toMatch(/<button type="button" class="btn" disabled="" data-testid="trace-step-back">Back<\/button>/);
    expect(first).toContain('>Next</button>');
    const last = html(controller(walk(), stepping(walk(), null, 4)));
    expect(last).toContain('>Done</button>');
    expect(last).toContain('The walk ends at nas-01.');
  });

  it('offers every pool member at the pool, in no order, and the reply’s note on its first hop', () => {
    const r = pooled();
    const pool = html(controller(r, stepping(r, null, 1)));
    expect(pool).toContain('Walk on to a member; they are in no order');
    expect(pool).toContain('10.50.0.21:443 · web-1');
    expect(pool).toContain('10.50.0.22:443 · web-2');
    const reply = html(controller(r, stepping(r, 0, 4)));
    expect(reply).toContain('automap');
    expect(reply).toContain('the reply · hop 1 of 3');
    const end = html(controller(r, stepping(r, 0, 6)));
    expect(end).toContain('Walk another member');
    expect(end).not.toContain('>10.50.0.21:443 · web-1</button>');
    expect(end).toContain('>10.50.0.22:443 · web-2</button>');
    const short = html(controller(r, stepping(r, 1, 2)));
    expect(short).toContain('Could not establish: no route to 10.50.0.22');
  });

  it('never says a verdict word', () => {
    const r = pooled();
    const all = [0, 1, 2, 3, 4].map((i) => html(controller(walk(), stepping(walk(), null, i)))).concat([0, 1, 2, 3, 4, 5, 6].map((i) => html(controller(r, stepping(r, 0, i)))));
    const text = all.join(' ').toLowerCase();
    for (const w of VERDICT_WORDS) expect(text).not.toContain(w);
  });
});
