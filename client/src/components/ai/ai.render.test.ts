import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { helperAppConfig, helperPairCommand, parseKey, parseOnly, parsePolicy, plainWords, SITE_DEFAULT_WORK, type AiIdea, type WorkLevels, type AiKeyView, type AiOverview } from '../../api/ai';
import { accessOf, workInEffect } from './Access';
import { WorkTable, workInWords } from './WorkTable';
import { AiIdeasPanel, aiIdeasTab } from './AiIdeas';
import { MAX_BATCH, planIdeaDetails, planIdeaDiff, planIdeaHeadline, type PlanIdea } from '../../api/aiPlanIdeas';
import { acceptWords, doneWords, groupIdeas, selectableIdeas, Uses } from './PlanIdeas';
import { keyAppName, rulesInWords, stateWords } from './AiPanel';
import { InAppTiers } from './InAppTiers';
import { HowToConnect, whyCannotConnect } from './HowToConnect';
import { Info, until } from './parts';

const idea = (over: Partial<AiIdea> = {}): AiIdea => ({
  id: 'I1',
  key: 'K1',
  owner: 'A1',
  ownerName: 'Key Maker',
  title: 'Give core-sw-02 its own uplink',
  why: 'One link is a single point of failure.',
  steps: [{ action: 'connect', target: 'D1', text: 'Connect core-sw-02 to edge-fw-01' }],
  changes: null,
  preview: null,
  operations: [],
  createdAt: 0,
  state: 'open',
  decidedBy: null,
  decidedAt: null,
  version: 1,
  ...over,
});

const state = (ideas: AiIdea[], plan: PlanIdea[] = []) => ({
  ideas,
  open: ideas.filter((i) => i.state === 'open'),
  targets: new Set(['D1']),
  plan,
  planOpen: plan.filter((i) => i.state === 'open'),
  reload: () => undefined,
});

const planIdea = (over: Partial<PlanIdea> = {}): PlanIdea => ({
  id: 'P1',
  key: 'K1',
  owner: 'A1',
  ownerName: 'Key Maker',
  kind: 'prefix',
  action: 'add',
  target: null,
  targetLabel: '',
  before: {},
  group: '',
  stale: false,
  uses: [],
  needsSteward: false,
  folder: null,
  fields: { prefix: '10.0.30.0/24', status: 'active', is_pool: false, mark_utilised: false },
  why: 'The new lab switch needs a subnet.',
  state: 'open',
  decidedBy: null,
  record: null,
  createdAt: 0,
  decidedAt: null,
  version: 1,
  ...over,
});

describe('AI ideas on a design', () => {
  it('shows each idea with who sent it, its steps, and Accept and Dismiss for someone who can draw', () => {
    const out = renderToStaticMarkup(
      createElement(AiIdeasPanel, {
        organisationId: 'O',
        designId: 'D',
        state: state([idea()]),
        nameOf: (id: string) => (id === 'D1' ? 'core-sw-02' : null),
        onShow: () => undefined,
        canDraw: true,
        onPlan: () => undefined,
      }),
    );
    expect(out).toContain('Give core-sw-02 its own uplink');
    expect(out).toContain('>Make it a plan<');
    expect(out).toContain('Key Maker’s connection');
    expect(out).toContain('Show core-sw-02');
    expect(out).toContain('>Mark done<');
    expect(out).toContain('accepting changes nothing');
    expect(out).toContain('>Dismiss<');
  });

  it('says Accept and apply, and how much it makes, when the idea carries the change', () => {
    const out = renderToStaticMarkup(
      createElement(AiIdeasPanel, { organisationId: 'O', designId: 'D', state: state([idea({ changes: 3 })]), nameOf: () => null, canDraw: true }),
    );
    expect(out).toContain('>Accept and apply<');
    expect(out).toContain('makes 3 changes in this design, as your edit');
    expect(out).not.toContain('>Mark done<');
  });

  it('offers Show on canvas for a proposed change, and says in words what it would do', () => {
    const preview = { changes: ['device:D1'], removes: ['cable:C1'], adds: [{ kind: 'Device', name: 'core-sw9' }], links: [] };
    const out = renderToStaticMarkup(
      createElement(AiIdeasPanel, {
        organisationId: 'O',
        designId: 'D',
        state: state([idea({ changes: 3, preview })]),
        nameOf: () => null,
        canDraw: true,
        onPreview: () => undefined,
      }),
    );
    expect(out).toContain('>Show on canvas<');
    expect(out).toContain('It changes 1 thing, removes 1, adds Device “core-sw9”.');
    const stepsOnly = renderToStaticMarkup(
      createElement(AiIdeasPanel, { organisationId: 'O', designId: 'D', state: state([idea()]), nameOf: () => null, canDraw: true, onPreview: () => undefined }),
    );
    expect(stepsOnly).not.toContain('Show on canvas');
  });

  it('does not offer Make it a plan for an idea that already adds a maintenance plan: Accept and apply adds it', () => {
    const preview = { changes: [], removes: [], adds: [{ kind: 'MaintenancePlan', name: 'plan_srx' }], links: [] };
    const out = renderToStaticMarkup(
      createElement(AiIdeasPanel, {
        organisationId: 'O',
        designId: 'D',
        state: state([idea({ changes: 15, preview })]),
        nameOf: () => null,
        canDraw: true,
        onPlan: () => undefined,
      }),
    );
    expect(out).toContain('>Accept and apply<');
    expect(out).not.toContain('Make it a plan');
  });

  it('gives a reader no buttons, and says who decides', () => {
    const out = renderToStaticMarkup(
      createElement(AiIdeasPanel, { organisationId: 'O', designId: 'D', state: state([idea()]), nameOf: () => null, canDraw: false }),
    );
    expect(out).not.toContain('>Mark done<');
    expect(out).not.toContain('Make it a plan<');
    expect(out).toContain('Someone who can draw here');
  });

  it('is a side tab only while there is something to decide or it is open', () => {
    expect(aiIdeasTab(state([]), false, () => undefined, null)).toBeNull();
    expect(aiIdeasTab(state([idea()]), false, () => undefined, null)).toMatchObject({ id: 'ai-ideas', count: 1 });
    expect(aiIdeasTab(state([]), true, () => undefined, null)).toMatchObject({ id: 'ai-ideas', count: 0 });
    expect(aiIdeasTab(state([], [planIdea()]), false, () => undefined, null)).toMatchObject({ id: 'ai-ideas', count: 1 });
  });
});

describe('AI ideas for the IP plan', () => {
  it('shows a waiting plan idea under the design ideas, with Add to IP plan and Dismiss', () => {
    const out = renderToStaticMarkup(
      createElement(AiIdeasPanel, {
        organisationId: 'O',
        designId: 'D',
        state: state([], [planIdea(), planIdea({ id: 'P2', state: 'accepted', record: 'R1' })]),
        nameOf: () => null,
        canDraw: true,
      }),
    );
    expect(out).toContain('For the IP plan');
    expect(out).toContain('Add the prefix 10.0.30.0/24');
    expect(out).toContain('The new lab switch needs a subnet.');
    expect(out).toContain('>Add to IP plan<');
    expect(out).toContain('>Dismiss<');
    expect(out).not.toContain('Nothing waiting');
    expect(out.match(/data-testid="ai-plan-idea"/g)).toHaveLength(1);
  });

  it('leaves the buttons to someone who can plan, and shows nothing when none wait', () => {
    const viewer = renderToStaticMarkup(
      createElement(AiIdeasPanel, { organisationId: 'O', designId: 'D', state: state([], [planIdea()]), nameOf: () => null, canDraw: false }),
    );
    expect(viewer).not.toContain('>Add to IP plan<');
    expect(viewer).toContain('Someone who can plan addresses here');
    const none = renderToStaticMarkup(createElement(AiIdeasPanel, { organisationId: 'O', designId: 'D', state: state([]), nameOf: () => null, canDraw: true }));
    expect(none).not.toContain('For the IP plan');
  });

  it('says what each kind adds, in the plan\'s words, and never shows an id', () => {
    expect(planIdeaHeadline({ kind: 'vlan', fields: { vid: '30', name: 'cameras', group: '01JGROUP00000000000000000A' } })).toBe('Add VLAN 30 “cameras”');
    expect(planIdeaHeadline({ kind: 'reservation', fields: { address: '10.0.30.9', reason: 'printer' } })).toBe('Reserve 10.0.30.9');
    expect(planIdeaHeadline({ kind: 'asn', fields: { asn: '64512' } })).toBe('Add AS 64512');
    const details = planIdeaDetails({ kind: 'vlan', fields: { vid: '30', status: 'active', group: '01JGROUP00000000000000000A' } }).join(' · ');
    expect(details).toBe('Status active · Names a VLAN group on the plan');
    expect(details).not.toContain('01JGROUP');
    expect(planIdeaDetails({ kind: 'prefix', fields: { prefix: '10.0.5.0/24', name: 'Personal', status: 'active' } }).join(' · ')).toBe('Name Personal · Status active');
  });
});

describe('the words the AI screens use', () => {
  const key = (over: Partial<AiKeyView>): AiKeyView => ({
    id: 'K',
    audience: ['ai'],
    kind: 'connector',
    app: 'claude',
    owner: 'A',
    ownerName: 'Key Maker',
    ownerEmail: 'key@example.org',
    aiAccount: null,
    label: 'Claude',
    scopes: [],
    sees: ['layout'],
    mayRecommend: true,
    mayChange: false,
    work: SITE_DEFAULT_WORK,
    createdAt: 0,
    expiresAt: 0,
    state: 'on',
    stoppedAt: null,
    stoppedBy: null,
    stoppedByKind: null,
    stoppedReason: null,
    lastUsedAt: null,
    lastUsedFrom: null,
    requestsToday: 0,
    mine: true,
    version: 1,
    ...over,
  });

  it('names the app and who turned a connection off', () => {
    expect(keyAppName(key({}))).toBe('Claude');
    expect(keyAppName(key({ app: 'helper', kind: 'helper' }))).toBe('Fathom AI helper');
    expect(stateWords(key({ state: 'disabled', stoppedByKind: 'operator' }))).toBe('Off by admin');
    expect(stateWords(key({ state: 'disabled', stoppedByKind: 'steward' }))).toBe('Off by a Steward');
  });

  it('counts time the way a person reads it', () => {
    expect(until(86400 * 10, 0)).toBe('in 10 days');
    expect(until(0, 10)).toBe('ended');
  });

  it('draws the "i" closed, as a button that says what it explains', () => {
    const out = renderToStaticMarkup(createElement(Info, { label: 'What a connection is', children: 'Hidden until pressed' }));
    expect(out).toContain('aria-label="What a connection is"');
    expect(out).toContain('aria-expanded="false"');
    expect(out).not.toContain('Hidden until pressed');
  });
});

describe('Connect an AI app', () => {
  const overview = (over: Partial<AiOverview> = {}): AiOverview => ({
    server: { allowed: true, reason: null, work: SITE_DEFAULT_WORK },
    policy: {
      allowed: true,
      makers: [],
      inAppTiers: [],
      ceiling: ['layout', 'addresses'],
      apps: ['claude'],
      maxDays: 90,
      secondPersonScopes: [],
      mayChange: false,
      work: SITE_DEFAULT_WORK,
      ideasOnlyScopes: [],
      noAiScopes: [],
      only: [],
      perMinute: 10,
      perDay: 300,
      apiAllowed: false,
      apiPerDay: 20000,
      maxRemovals: 20,
      changedBy: null,
      changedAt: null,
      version: 1,
    },
    steward: false,
    canMake: true,
    keys: [],
    deployment: 'dep',
    connector: null,
    ...over,
  });
  const draw = (o: AiOverview) =>
    renderToStaticMarkup(
      createElement(HowToConnect, {
        organisationId: 'O',
        organisationName: 'Acme',
        overview: o,
        folders: [],
        origin: 'https://fathom.example.org',
        onMade: () => undefined,
      }),
    );

  it('offers the helper key when apps cannot sign in, with the line to run and the form', () => {
    const out = draw(overview());
    expect(out).toContain('node fathom-ai.mjs pair https://fathom.example.org');
    expect(out).toContain('not a personal one');
    expect(out).toContain('Which AI account the app is signed in to');
    expect(out).toContain('href="/fathom-ai.mjs"');
    expect(out).toContain('>Make key<');
    expect(out).toContain('claude mcp add fathom -- node /path/to/fathom-ai.mjs');
  });

  it('opens on the sign-in address when the connector is on', () => {
    const out = draw(overview({ connector: 'https://fathom.example.org/mcp' }));
    expect(out).toContain('data-testid="ai-connector-url">https://fathom.example.org/mcp<');
    expect(out).not.toContain('>Make key<');
  });

  it('shows no form, and says who can change it, when the person may not connect', () => {
    const out = draw(overview({ canMake: false }));
    expect(out).not.toContain('>Make key<');
    expect(out).toContain('has to name you');
    expect(whyCannotConnect(overview({ server: { allowed: false, reason: null, work: SITE_DEFAULT_WORK } }), 'Acme')).toContain('whole server');
    expect(whyCannotConnect(overview(), 'Acme')).toBeNull();
  });

  it('offers "May propose changes" only when the organisation allows it, unticked', () => {
    expect(draw(overview())).not.toContain('May propose changes');
    const on = overview();
    on.policy.mayChange = true;
    const out = draw(on);
    expect(out).toContain('May propose changes');
    expect(out).not.toMatch(/data-testid="ai-helper-may-change"[^>]*checked/);
  });

  it('says in plain words that a connection may change designs, and the risk', () => {
    const words = plainWords({ scopes: [], sees: ['layout'], mayRecommend: true, mayChange: true }, () => 'x');
    expect(words.join(' ')).toContain('propose changes where you can draw');
    expect(words.join(' ')).toContain('Text inside a design can steer an AI');
    expect(plainWords({ scopes: [], sees: ['layout'], mayRecommend: true }, () => 'x').join(' ')).not.toContain('change designs');
  });

  it('writes the app settings with the path the person gives', () => {
    expect(helperPairCommand('https://f.example')).toBe('node fathom-ai.mjs pair https://f.example');
    const c = helperAppConfig('/home/me/fathom-ai.mjs');
    expect(JSON.parse(c.json)).toEqual({ mcpServers: { fathom: { command: 'node', args: ['/home/me/fathom-ai.mjs'] } } });
  });
});

describe('the line at the top of the AI page', () => {
  const policy = {
    allowed: true,
    makers: ['A1', 'A2'],
    inAppTiers: [] as ('addresses' | 'notes')[],
    ceiling: ['layout', 'addresses'] as const,
    maxDays: 90,
    secondPersonScopes: [],
    apps: ['claude', 'claude-code'] as const,
    mayChange: false,
    work: SITE_DEFAULT_WORK,
    ideasOnlyScopes: [],
    noAiScopes: [],
    only: [],
    perMinute: 10,
    perDay: 300,
    apiAllowed: false,
    apiPerDay: 20000,
    maxRemovals: 20,
    changedBy: null,
    changedAt: null,
    version: 1,
  };

  it('offers Fathom’s own AI the addresses and notes only within the ceiling', () => {
    const pol = { ...policy, ceiling: [...policy.ceiling], apps: [...policy.apps], inAppTiers: ['addresses' as const] };
    const out = renderToStaticMarkup(createElement(InAppTiers, { organisationId: 'o', policy: pol, onSaved: () => {}, onError: () => {} }));
    expect(out).toContain('What Fathom’s own AI reads');
    expect(out).toContain('Turning one off applies to the next question');
    // Notes is above the ceiling here: shown, disabled, and says why.
    expect(out).toMatch(/disabled[^>]*><span>[^<]*Notes[\s\S]*raise that first/);
    // Addresses is within it and chosen.
    expect(out).toMatch(/checked=""[^>]*><span>Addresses/);
  });

  it('says in one sentence what the rules allow', () => {
    expect(rulesInWords({ ...policy, ceiling: [...policy.ceiling], apps: [...policy.apps] }, true)).toBe(
      'AI is on. Claude and Claude Code may connect, for 2 people, seeing at most the layout and addresses, for up to 90 days. An AI may propose changes to edit the design, draft maintenance plans and troubleshoot, and send ideas to draft documents.',
    );
  });

  it('sends a Steward to AI rules when AI is off, and tells anyone else who can turn it on', () => {
    const off = { ...policy, allowed: false, ceiling: [...policy.ceiling], apps: [...policy.apps] };
    expect(rulesInWords(off, true)).toMatch(/turn it on in AI rules/);
    expect(rulesInWords(off, false)).toBe('AI is off here. A Steward can turn it on.');
  });
});

describe('what an AI may do, by kind of work', () => {
  it('reads a policy from before the levels from its one tick, with working through a plan off', () => {
    expect(parsePolicy({ mayChange: true }).work).toEqual(SITE_DEFAULT_WORK);
    // A row from before drafting documents: ideas, but never more than it allowed.
    expect(parsePolicy({ work: { design: 'off', plans: 'off', issues: 'off', doing: 'off' } }).work.docs).toBe('off');
    expect(parsePolicy({ work: { design: 'propose', plans: 'off', issues: 'off', doing: 'off' } }).work.docs).toBe('ideas');
    expect(parsePolicy({ mayChange: false }).work).toEqual({ design: 'ideas', plans: 'ideas', issues: 'ideas', doing: 'off', docs: 'ideas' });
    expect(parsePolicy({ work: { design: 'off', plans: 'propose', issues: 'ideas', doing: 'propose', docs: 'ideas' } }).work.doing).toBe('propose');
  });

  it('shows every layer above, cannot choose past the strictest, and names the layer holding it', () => {
    const out = renderToStaticMarkup(
      createElement(WorkTable, {
        value: { design: 'ideas', plans: 'propose', issues: 'off', doing: 'off', docs: 'ideas' },
        above: [
          { name: 'Server', setBy: 'set by the admin', levels: { design: 'propose', plans: 'propose', issues: 'propose', doing: 'off', docs: 'ideas' } },
          { name: 'Organisation', setBy: 'set by Stewards', levels: { design: 'ideas', plans: 'propose', issues: 'propose', doing: 'propose', docs: 'ideas' } },
        ],
        own: { name: 'This connection', setBy: 'yours' },
        onChange: () => {},
        testId: 't',
      }),
    );
    expect(out).toMatch(/aria-label="Edit the design: Proposes"[^>]*disabled/);
    expect(out).not.toMatch(/aria-label="Draft maintenance plans: Proposes"[^>]*disabled/);
    expect(out).toMatch(/aria-label="Work through a plan: Ideas"[^>]*disabled/);
    expect(out).toContain('In effect');
    expect(out).toContain('Limited by the organisation');
    expect(out).toContain('Limited by the server');
    // Troubleshooting is off by the connection's own choice: nothing above holds it.
    expect(out.match(/data-work="issues".*?<\/tr>/s)?.[0]).not.toContain('Limited by');
  });

  it('with no layer above, is just the one column', () => {
    const out = renderToStaticMarkup(
      createElement(WorkTable, { value: SITE_DEFAULT_WORK, own: { name: 'Server', setBy: 'set here' }, onChange: () => {}, testId: 'a' }),
    );
    expect(out).not.toContain('In effect');
    expect(out).not.toMatch(/disabled/);
  });

  it('puts a connection in one word', () => {
    const none: WorkLevels = { design: 'ideas', plans: 'ideas', issues: 'ideas', doing: 'off', docs: 'ideas' };
    const all: WorkLevels = { design: 'propose', plans: 'propose', issues: 'propose', doing: 'off', docs: 'ideas' };
    expect(accessOf(['layout'], none, true)).toBe('safe');
    expect(accessOf(['layout', 'addresses'], none, true)).toBe('medium');
    expect(accessOf(['layout'], { ...none, plans: 'propose' }, true)).toBe('medium');
    expect(accessOf(['layout'], { ...none, design: 'propose' }, false)).toBe('critical');
    expect(accessOf(['layout', 'notes'], none, true)).toBe('critical');
    expect(accessOf(['layout', 'addresses', 'notes'], all, false)).toBe('critical');
    expect(accessOf(['layout', 'addresses', 'notes'], all, true)).toBe('full');
    expect(workInEffect(all, none, { ...all, doing: 'propose', docs: 'ideas' })).toEqual(none);
  });

  it('says the levels in a sentence', () => {
    expect(workInWords({ design: 'ideas', plans: 'propose', issues: 'off', doing: 'off', docs: 'ideas' })).toBe(
      'An AI may propose changes to draft maintenance plans, and send ideas to edit the design and draft documents.',
    );
    expect(workInWords({ design: 'off', plans: 'off', issues: 'off', doing: 'off', docs: 'off' })).toBe('An AI may do nothing.');
  });

  it('takes a typed list of kinds and fields and names the ones that are not', () => {
    expect(parseOnly('Device\nPort.description, Device\n\n bad entry ')).toEqual({
      entries: ['Device', 'Port.description', 'bad entry'],
      bad: ['bad entry'],
    });
  });
});

describe('AI changes and releases for the IP plan', () => {
  const change = (over: Partial<PlanIdea> = {}) =>
    planIdea({
      id: 'C1',
      action: 'change',
      target: 'R1',
      targetLabel: '10.0.20.0/24',
      fields: { role: 'wired staff', vlan: null },
      before: { role: 'staff', vlan: '20' },
      why: 'It is wired only.',
      ...over,
    });
  const release = (over: Partial<PlanIdea> = {}) =>
    planIdea({
      id: 'X1',
      kind: 'range',
      action: 'release',
      target: 'R2',
      targetLabel: '10.0.20.100-10.0.20.199',
      fields: {},
      before: { range: '10.0.20.100-10.0.20.199', status: 'active' },
      uses: [{ what: 'record', label: '10.0.20.150/24', how: 'sits inside it', detail: 'IpamAddress' }],
      ...over,
    });
  const panel = (plan: PlanIdea[], canDraw = true) =>
    renderToStaticMarkup(createElement(AiIdeasPanel, { organisationId: 'O', designId: 'D', state: state([], plan), nameOf: () => null, canDraw }));

  it('says a VLAN group idea and the VLANs that wait for it in plain words, and holds Accept for a person who is no Steward', () => {
    const group = planIdea({ id: 'G1', kind: 'vlan_group', fields: { name: 'Bnuuy', vid_ranges: ['10-50'] }, group: 'first fill', needsSteward: true });
    expect(planIdeaHeadline(group)).toBe('Add the VLAN group Bnuuy');
    expect(planIdeaDetails(group).join(' · ')).toBe('VLAN numbers 10–50');
    expect(doneWords(group)).toBe('Added the VLAN group Bnuuy to the IP plan.');
    const vlan = planIdea({ id: 'V1', kind: 'vlan', fields: { group: 'idea:Bnuuy', vid: '10', name: 'Personal', status: 'active' } });
    expect(planIdeaDetails(vlan).join(' · ')).toBe('Status active · In the VLAN group Bnuuy, made with it');
    const shown = panel([group]);
    expect(shown).toContain('Only a Steward can make a VLAN group');
    expect(shown).toMatch(/<button[^>]*disabled=""[^>]*>Add to IP plan<\/button>/);
    // A Steward sees no warning and may accept.
    const steward = panel([{ ...group, needsSteward: false }]);
    expect(steward).not.toContain('Only a Steward can make');
    expect(selectableIdeas([group, vlan]).map((i) => i.id)).toEqual(['V1']);
    // A VLAN waiting for a group that is only an idea is accepted with it, not alone.
    const together = panel([{ ...group, needsSteward: false }, vlan]);
    expect(together).toContain('which isn’t made yet');
    expect(together).toMatch(/Add VLAN 10[\s\S]*<button[^>]*disabled=""[^>]*>Add to IP plan<\/button>/);
    expect(panel([vlan])).not.toContain('which isn’t made yet');
  });

  it('shows a change as before and after, the old value struck and the new one marked', () => {
    const out = panel([change()]);
    expect(out).toContain('Change the prefix 10.0.20.0/24');
    expect(out).toContain('class="ai-diff__old">staff<');
    expect(out).toContain('class="ai-diff__new">wired staff<');
    expect(out).toContain('(cleared)');
    expect(out).toContain('>Apply change<');
    expect(out).not.toContain('>Add to IP plan<');
  });

  it('shows what a release removes, and never says nothing uses it before that is known', () => {
    const out = panel([release()]);
    expect(out).toContain('Remove the range 10.0.20.100-10.0.20.199');
    expect(out).toContain('Checking what still uses it');
    expect(out).not.toContain('Nothing else in the plan');
    // Until what uses it is known, it cannot be removed.
    expect(out).toMatch(/<button[^>]*disabled=""[^>]*>Remove<\/button>/);
    expect(acceptWords({ action: 'release', kind: 'reservation' })).toBe('Release');
  });

  it('says what still uses a release once known, that nothing does, or that it could not be checked', () => {
    const show = (idea: PlanIdea, found: Parameters<typeof Uses>[0]['found']) => renderToStaticMarkup(createElement(Uses, { idea, found }));
    const ready = show(release(), { status: 'ready', devices: [{ what: 'device', label: 'printer-2f', how: 'holds 10.0.20.150', detail: 'Floor 2' }] });
    expect(ready).toContain('Still uses it (2)');
    expect(ready).toContain('10.0.20.150/24');
    expect(ready).toContain('printer-2f');
    expect(show(release({ uses: [] }), { status: 'ready', devices: [] })).toContain('Nothing else in the plan');
    const failed = show(release({ uses: [] }), { status: 'error' });
    expect(failed).toContain('Couldn’t check');
    expect(failed).not.toContain('Nothing else in the plan');
    expect(show(release({ uses: [] }), undefined)).not.toContain('Nothing else in the plan');
  });

  it('offers a release to a batch only once what uses it is known', () => {
    const r = release();
    expect(selectableIdeas([r], new Set())).toHaveLength(0);
    expect(selectableIdeas([r], new Set(['X1']))).toHaveLength(1);
  });

  it('marks an out-of-date idea, and will not let it be accepted', () => {
    const out = panel([change({ stale: true })]);
    expect(out).toContain('Out of date');
    expect(out).toMatch(/<button[^>]*disabled=""[^>]*>Apply change<\/button>/);
    expect(out).toContain('>Dismiss<');
  });

  it('offers accepting several only when there are several, and only to someone who can plan', () => {
    const two = panel([change(), release()]);
    expect(two).toContain('Select all shown (1 of 2)');
    expect(two).toContain('Review selected');
    expect(two).toContain('Dismiss selected');
    expect(panel([change()])).not.toContain('Select all shown');
    expect(panel([change(), release()], false)).not.toContain('Select all shown');
    // An out-of-date idea is not picked by "select all".
    expect(panel([change(), release({ stale: true })])).toContain('Select all shown (1 of 2)');
  });

  it('groups ideas sent together and caps what select-all takes', () => {
    const ideas = [change({ id: 'a', group: 'split' }), planIdea({ id: 'b', group: 'split' }), planIdea({ id: 'c' })];
    expect(groupIdeas(ideas).map((g) => [g.label, g.ideas.length])).toEqual([['split', 2], ['', 1]]);
    expect(panel(ideas)).toContain('Sent together: split (2)');
    const many = Array.from({ length: MAX_BATCH + 5 }, (_, i) => planIdea({ id: `m${i}` }));
    expect(selectableIdeas(many)).toHaveLength(MAX_BATCH);
  });

  it('says what each did in the line after it is decided, and diffs a release as all removed', () => {
    expect(doneWords(change())).toBe('Changed the prefix 10.0.20.0/24.');
    expect(doneWords(release())).toBe('Removed the range 10.0.20.100-10.0.20.199.');
    expect(doneWords(planIdea())).toBe('Added the prefix 10.0.30.0/24 to the IP plan.');
    expect(planIdeaDiff(release()).map((r) => [r.label, r.before, r.after])).toEqual([
      ['Range', '10.0.20.100-10.0.20.199', ''],
      ['Status', 'active', ''],
    ]);
    expect(planIdeaDiff(planIdea())).toEqual([]);
  });
});

describe('the API door (ADR-0116)', () => {
  it('is off, and a key is for AI only, unless the server says otherwise', () => {
    const p = parsePolicy({});
    expect(p.apiAllowed).toBe(false);
    expect(p.apiPerDay).toBe(20000);
    expect(parsePolicy({ apiAllowed: true, apiPerDay: 50 })).toMatchObject({ apiAllowed: true, apiPerDay: 50 });
    const k = parseKey({ id: 'K', version: 1 });
    expect(k.audience).toEqual(['ai']);
    expect(parseKey({ id: 'K', version: 1, audience: ['api', 'web'] }).audience).toEqual(['api']);
  });
});
