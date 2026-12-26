// What a team's page and a person's page say of Purchases access (ADR-0111 decision 2.3 and 2.5).
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { uncoveredMembers, type Grant } from '../../api/purchaseGrants';
import type { Person } from '../../api/people';
import type { Teams } from '../../api/teams';
import { wholeSteward } from '../organisation/model';
import { TeamsView } from '../teams/TeamsPage';
import { ownWords, PersonPurchasesView, teamWords } from './PersonPurchases';

const NOT_PURCHASES = 'Has the team’s folders, not Purchases through this team.';
const ends = Math.floor(new Date(2027, 0, 1).getTime() / 1000);
const grant = (over: Partial<Grant>): Grant => ({
  act: 'G', subject: 'A', sort: 'person', name: '', level: ['read'], ends: 0, signedBy: 'S', at: 0, counts: true, ended: false, members: [], ...over,
});
const teamGrant = (over: Partial<Grant> = {}) =>
  grant({
    subject: 'T', sort: 'team', name: 'Field', level: ['receive'],
    members: [
      { account: 'A', name: 'Ana', act: 'M1', covered: true },
      { account: 'B', name: 'Ben', act: 'M2', covered: false },
    ],
    ...over,
  });

const teams: Teams = {
  steward: true,
  roles: [],
  people: [],
  teams: [
    {
      id: 'T', slug: 'field', name: 'Field', leads: [], supervisors: [], roles: [], grants: [], mayStaff: true,
      members: [
        { account: 'A', name: 'Ana', act: 'M1' },
        { account: 'B', name: 'Ben', act: 'M2' },
      ],
    },
  ],
};
const teamPage = (grants?: Grant[]) => {
  const noop = () => undefined;
  return renderToStaticMarkup(
    createElement(TeamsView, {
      teams, me: 'S', where: 'steward', scopes: [], grantable: [], open: 'T', history: [], busy: false, error: null, notice: null,
      onOpen: noop, onAct: noop, onRename: noop, onDefineRole: noop, ...(grants ? { grants } : {}),
    }),
  );
};

describe('a team’s page', () => {
  it('says beside a member the grant does not cover that they have no Purchases through it', () => {
    const html = teamPage([teamGrant()]);
    const rows = html.split('<li');
    expect(rows.find((r) => r.includes('Ben'))).toContain(NOT_PURCHASES);
    expect(rows.find((r) => r.includes('Ana'))).not.toContain(NOT_PURCHASES);
  });

  it('says nothing where the team has no Receive, or nobody was told', () => {
    for (const none of [undefined, [], [teamGrant({ level: [] })], [teamGrant({ counts: false })], [teamGrant({ ended: true, ends })]]) {
      expect(teamPage(none)).not.toContain(NOT_PURCHASES);
    }
    expect(uncoveredMembers([teamGrant()], 'other').size).toBe(0);
  });
});

describe('a person’s Purchases access, row by row of the table', () => {
  it('their own newest row', () => {
    expect(ownWords(undefined)).toEqual({ words: 'Nothing has been given to them by name.', teams: true });
    expect(ownWords(grant({ level: ['receive', 'read'] }))).toEqual({ words: 'Receive and Read, with no end date.', teams: true });
    expect(ownWords(grant({ ends }))).toEqual({ words: 'Read, until 31 Dec 2026.', teams: true });
    expect(ownWords(grant({ ends, ended: true }))).toEqual({ words: 'Read ended on 31 Dec 2026. It gives nothing now.', teams: true });
    // The empty set takes access away whether or not it counts.
    for (const counts of [true, false]) expect(ownWords(grant({ level: [], counts }))).toEqual({ words: 'No access: it was taken away, and no team gives it back.', teams: false });
    expect(ownWords(grant({ counts: false })).teams).toBe(false);
    expect(ownWords(grant({ counts: false })).words).toContain('does not count');
  });

  it('what a team gives', () => {
    expect(teamWords(teamGrant(), 'A')).toBe('Receive from the team Field, with no end date.');
    expect(teamWords(teamGrant(), 'B')).toBe('Nothing from the team Field: they were added after it was signed.');
    expect(teamWords(teamGrant({ level: [] }), 'A')).toContain('taken away');
    expect(teamWords(teamGrant({ counts: false }), 'A')).toContain('does not count');
    expect(teamWords(teamGrant({ ends, ended: true }), 'A')).toContain('it ended on 31 Dec 2026');
  });

  const page = (grants: Grant[] | null, steward = false) =>
    renderToStaticMarkup(createElement(PersonPurchasesView, { grants, account: 'A', name: 'Ana', steward, onOpenAccess: () => {} }));

  it('lists their own and their teams’, with the way to Who can see purchases', () => {
    const html = page([grant({}), teamGrant()]);
    expect(html).toContain('Read, with no end date.');
    expect(html).toContain('Receive from the team Field');
    expect(html).toContain('Who can see purchases');
    expect(page([grant({ level: [] }), teamGrant()])).not.toContain('from the team Field');
  });

  it('says a Steward of the whole organisation has Edit without being listed', () => {
    expect(page([], true)).toContain('has Edit without being listed');
    const at = (scopeId: string | null, effectiveFromUnix: number) =>
      wholeSteward({ access: [{ capability: 'steward', scopeId, effectiveFromUnix, expiresAtUnix: null }] } as unknown as Person, 100);
    expect([at(null, 1), at('S1', 1), at(null, 200)]).toEqual([true, false, false]);
  });
});
