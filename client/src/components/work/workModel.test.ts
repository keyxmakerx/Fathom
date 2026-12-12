import { describe, expect, it } from 'vitest';

import { parseDesignWork, parseWork, type WorkRow } from '../../api/work';
import { DEVICE_WORDS } from '../drawing/contextMenuItems';
import { NO_FILTERS, WORK_EMPTY, busyWords, clashWords, clashes, frozenWords, initialsOfName, loadFilters, saveFilters, startFilters, isLate, numberOf, sections, sitesOf, stateLine, whereOf, whoOf } from './workModel';

const enc = (o: unknown) => new TextEncoder().encode(JSON.stringify(o));

function row(over: Partial<WorkRow>): WorkRow {
  return {
    design: 'd1',
    designName: 'Lab',
    element: 'maintenance-plan:1',
    open: 'maintenance-plan:1',
    kind: 'plan',
    number: 1,
    title: 'Junos upgrade',
    device: '',
    place: '',
    isOpen: true,
    state: 'planned',
    when: '',
    assigned: '',
    ticket: '',
    steps: 0,
    stepsDone: 0,
    stepsDifferently: 0,
    comments: 0,
    clashes: [],
    unseen: null,
    busy: [],
    freezeCheck: null,
    ...over,
  };
}

describe('the Work tab (sign-off r74)', () => {
  it('reads the server answer: rows with their work, names and who is in each design', () => {
    const answer = parseWork(
      enc({
        hits: [
          {
            design: 'd1',
            designName: 'Lab',
            element: 'maintenance-plan:1',
            open: 'maintenance-plan:1',
            kind: 'plan',
            name: 'Junos upgrade',
            number: 7,
            work: { open: true, state: 'doing', when: '2026-11-11T22:00', assigned: 'A1', ticket: 'NET-42', steps: 6, stepsDone: 3, stepsDifferently: 0, comments: 2 },
          },
          { design: 'd1', element: 'device:1', kind: 'device', name: 'not work' },
        ],
        designs: 3,
        behind: 1,
        people: { A1: 'Key Maker' },
        here: { d1: [{ account: 'A1', name: 'Key Maker', initials: 'KM' }] },
        you: 'A1',
      }),
    );
    expect(answer.rows).toHaveLength(1);
    expect(answer.rows[0]).toMatchObject({ number: 7, state: 'doing', steps: 6, stepsDone: 3, ticket: 'NET-42', comments: 2 });
    expect(answer.people.A1).toBe('Key Maker');
    expect(answer.here.d1[0].initials).toBe('KM');
    expect(answer.you).toBe('A1');
    expect(parseDesignWork(enc({ numbers: { 'issue:1': 3 }, people: { A1: 'Key Maker' } }))).toEqual({ numbers: { 'issue:1': 3 }, people: { A1: 'Key Maker' } });
  });

  it('puts what is under way in Now and the rest in Coming up, soonest first, and counts each kind', () => {
    const rows = [
      row({ element: 'p1', state: 'doing', number: 1 }),
      row({ element: 'p2', state: 'planned', when: '2026-11-20', number: 2 }),
      row({ element: 'p3', state: 'planned', when: '2026-11-11', number: 3 }),
      row({ element: 'i1', kind: 'issue', state: 'open', number: 4, assigned: 'me' }),
      row({ element: 's1', kind: 'spare', state: 'on_order', when: '2026-11-07', number: 5, design: 'd2', designName: 'Office' }),
    ];
    const all = sections(rows, { kind: 'all', mine: false, clashes: false, design: '' }, 'me');
    // No date on either: the newest number first.
    expect(all.now.map((r) => r.element)).toEqual(['i1', 'p1']);
    expect(all.coming.map((r) => r.element)).toEqual(['s1', 'p3', 'p2']);
    expect(all.counts).toEqual({ all: 5, plan: 3, issue: 1, spare: 1 });
    expect(sections(rows, { kind: 'all', mine: true, clashes: false, design: '' }, 'me').now.map((r) => r.element)).toEqual(['i1']);
    expect(sections(rows, { kind: 'spare', mine: false, clashes: false, design: '' }, 'me').coming.map((r) => r.element)).toEqual(['s1']);
    expect(sections(rows, { kind: 'all', mine: false, clashes: false, design: 'd2' }, 'me').counts.all).toBe(1);
    expect(sitesOf(rows)).toEqual([
      { id: 'd1', name: 'Lab' },
      { id: 'd2', name: 'Office' },
    ]);
  });

  it('says each kind’s own state, and when something is late', () => {
    expect(stateLine(row({ state: 'doing', steps: 6, stepsDone: 3 }))).toBe('Doing · step 4 of 6');
    expect(stateLine(row({ state: 'doing', steps: 6, stepsDone: 3, stepsDifferently: 1 }))).toBe('Doing · step 4 of 6 · 1 went differently');
    expect(stateLine(row({ kind: 'spare', state: 'on_order', when: '2026-11-07' }))).toMatch(/^On order · due \w{3} 7 Nov$/);
    expect(stateLine(row({ kind: 'issue', state: 'closed', isOpen: false }))).toBe('Closed');
    expect(isLate(row({ kind: 'issue', state: 'open', when: '2026-11-01' }), '2026-11-02')).toBe(true);
    expect(isLate(row({ state: 'doing', when: '2026-11-01' }), '2026-11-02')).toBe(false);
    expect(isLate(row({ kind: 'issue', state: 'closed', isOpen: false, when: '2026-11-01' }), '2026-11-02')).toBe(false);
  });

  it('names who it is assigned to and who is in the design now, the assignee first', () => {
    const r = row({ assigned: 'A2' });
    const who = whoOf(r, {
      people: { A2: 'Jo Doe' },
      here: { d1: [{ account: 'A1', name: 'Key Maker', initials: 'KM' }, { account: 'A2', name: 'Jo Doe', initials: 'JD' }] },
    });
    expect(who.assigned).toEqual({ name: 'Jo Doe', initials: 'JD' });
    expect(who.inIt.map((p) => p.initials)).toEqual(['JD', 'KM']);
    expect(whoOf(row({ assigned: 'A9' }), { people: {}, here: {} }).gone).toBe(true);
    expect(initialsOfName('Key Maker')).toBe('KM');
    expect(initialsOfName('jd')).toBe('JD');
    expect(numberOf(row({ number: 12 }))).toBe('W-12');
    expect(numberOf(row({ number: null }))).toBe('…');
    expect(whereOf(row({ kind: 'issue', device: 'srx1500-lab', place: 'Core U12' }))).toBe('Lab › srx1500-lab · Core U12');
    expect(whereOf(row({}), 'd1')).toBe('This design');
  });
});

describe('the Work filters, kept for the session', () => {
  const memory = () => {
    const m = new Map<string, string>();
    return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
  };

  it('come back as they were left, per organisation', () => {
    const s = memory();
    saveFilters(s, 'org1', { kind: 'issue', mine: true, clashes: false, design: 'd2' });
    expect(loadFilters(s, 'org1')).toEqual({ kind: 'issue', mine: true, clashes: false, design: 'd2' });
    expect(loadFilters(s, 'org2')).toEqual(NO_FILTERS);
  });

  it('are the plain list when nothing, or nothing readable, was kept', () => {
    const s = memory();
    expect(loadFilters(undefined, 'org1')).toEqual(NO_FILTERS);
    s.setItem('fathom.work.filters.org1', '{not json');
    expect(loadFilters(s, 'org1')).toEqual(NO_FILTERS);
    s.setItem('fathom.work.filters.org1', JSON.stringify({ kind: 'nonsense', mine: 'yes', design: 4 }));
    expect(loadFilters(s, 'org1')).toEqual(NO_FILTERS);
  });
});

describe('Work as the design\'s fifth view (UI review r1, ui-r1-work)', () => {
  const memory = () => {
    const m = new Map<string, string>();
    return { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) };
  };

  it('starts on the open design, and Home on every site', () => {
    expect(loadFilters(memory(), 'org1', 'd1')).toEqual({ kind: 'all', mine: false, clashes: false, design: 'd1' });
    expect(loadFilters(memory(), 'org1')).toEqual(NO_FILTERS);
    expect(startFilters(null)).toEqual(NO_FILTERS);
  });

  it('keeps each design\'s filters apart from Home\'s, so "Every site" chosen in one is not forced on the other', () => {
    const s = memory();
    saveFilters(s, 'org1', { kind: 'plan', mine: false, clashes: false, design: '' }, 'd1');
    expect(loadFilters(s, 'org1', 'd1')).toEqual({ kind: 'plan', mine: false, clashes: false, design: '' });
    expect(loadFilters(s, 'org1')).toEqual(NO_FILTERS);
    expect(loadFilters(s, 'org1', 'd2')).toEqual({ kind: 'all', mine: false, clashes: false, design: 'd2' });
  });

  it('names the open design in the site menu before it has any work', () => {
    expect(sitesOf([], { id: 'd9', name: 'Closet B' })).toEqual([{ id: 'd9', name: 'Closet B' }]);
  });
});

describe('Work with nothing in it', () => {
  it('says what gathers here and how to start, in the words the Doing menu uses', () => {
    expect(WORK_EMPTY).toContain(DEVICE_WORDS.planChange.replace('…', ''));
    expect(WORK_EMPTY).toContain(DEVICE_WORDS.itsDown);
    expect(WORK_EMPTY).toMatch(/^[A-Z].*\.$/);
  });
});

describe('Work that clashes (sign-off r105 part 2)', () => {
  const clash = (number: number, maybe = false) => ({
    kind: 'plan' as const,
    design: 'd2',
    designName: 'Dallas',
    element: `maintenance-plan:${number}`,
    number,
    title: 'Replace PSU',
    stage: 'planned',
    window: { start: '2026-11-04T23:00', end: '2026-11-05T01:00' },
    assignedTo: '',
    team: '',
    author: '',
    devices: [{ id: 'device:1', name: 'core-sw1' }],
    ports: [],
    maybe,
  });

  it('reads each row\'s clashes, the unseen line and the person\'s other plans from the server', () => {
    const answer = parseWork(
      enc({
        hits: [
          {
            design: 'd1',
            element: 'maintenance-plan:40',
            kind: 'plan',
            open: 'maintenance-plan:40',
            name: 'Move uplinks',
            number: 40,
            work: { open: true, state: 'planned', when: '2026-11-04T22:00', assigned: 'A1' },
            clashes: [
              { kind: 'plan', design: 'd2', element: 'maintenance-plan:41', number: 41, title: 'Replace PSU', devices: [{ id: 'x', name: 'core-sw1' }], ports: [], maybe: false },
              { kind: 'unseen', devices: [{ id: 'y', name: 'edge-r1' }], maybe: false },
            ],
            busy: [{ design: 'd2', element: 'maintenance-plan:44', number: 44, title: 'Firmware', maybe: false }],
          },
        ],
        designs: 2,
        behind: 0,
        people: { A1: 'Sam' },
      }),
    );
    const r = answer.rows[0];
    expect(r.clashes.map((c) => c.number)).toEqual([41]);
    expect(r.unseen?.devices.map((d) => d.name)).toEqual(['edge-r1']);
    expect(busyWords(r, answer.people)).toBe('Sam is on W-44 then');
    expect(clashWords(r)).toBe('Clashes with W-41');
  });

  it('says "may clash" when only another time zone makes it a clash, and filters to the rows that clash', () => {
    const quiet = row({ element: 'p1' });
    const loud = row({ element: 'p2', clashes: [clash(41), clash(42, true)] });
    expect(clashWords(loud)).toBe('Clashes with W-41 · May clash with W-42 (another time zone)');
    const all = sections([quiet, loud], NO_FILTERS, 'me');
    expect(all.clashing).toBe(1);
    const only = sections([quiet, loud], { ...NO_FILTERS, clashes: true }, 'me');
    expect([...only.now, ...only.coming].map((r) => r.element)).toEqual(['p2']);
  });
});

describe('A planned window in a change freeze (ADR-0107 §3)', () => {
  const freeze = { id: 'F', scope: null, from: Date.UTC(2026, 11, 24) / 1000, to: Date.UTC(2026, 11, 27) / 1000, zone: 'Europe/London', reason: 'Holiday freeze', by: 'A', at: 0 };

  it('is marked as a clash on the site clock, and not when it falls outside', () => {
    const inside = row({ freezeCheck: { start: '2026-12-25T09:00', end: '', zone: 'Europe/London', freezes: [freeze] } });
    expect(frozenWords(inside)).toMatch(/^In a change freeze: Holiday freeze/);
    expect(clashes(inside)).toBe(true);
    const after = row({ freezeCheck: { start: '2026-12-28T09:00', end: '', zone: 'Europe/London', freezes: [freeze] } });
    expect(frozenWords(after)).toBe('');
  });
});
