import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { concatBytes, lp, u32LE, u64LE, utf8 } from '../../crypto/bytes';
import { parseOrganisationSessions, type OrganisationSession } from '../../api/sessions';
import { InviteForm } from './InvitePanel';
import { BrowsersPage, BROWSERS_PAGE_SIZE, endingWords, filterBrowsers, nameOf } from './BrowsersPage';
import { access, folder, person } from './fixtures';
import { soleStewardAt, whyNotRemovable } from './model';
import { PersonPage, giveNote } from './PeoplePanel';

// #50: a Steward's Signed-in browsers, making an existing member a Steward, removing
// organisation-wide access, and inviting from Share.

const noop = () => undefined;
const html = (el: Parameters<typeof renderToStaticMarkup>[0]) => renderToStaticMarkup(el);

const row = (account: string, n: number, over: Partial<OrganisationSession['session']> = {}): OrganisationSession => ({
  account,
  session: {
    sessionId: `S${String(n).padStart(25, '0')}`,
    browserLabel: n % 2 ? 'Firefox on Linux' : 'Safari on iPhone',
    addressClass: null,
    addressChanged: false,
    lastActiveUnix: 1_800_000_000 - n * 60,
    issuedAtUnix: 1_799_990_000,
    isCurrent: false,
    ...over,
  },
});

const people = [
  person({ account: 'ME', name: 'Key Maker', you: true, access: [access({ capability: 'steward', scopeId: null, genesis: true })] }),
  person({ account: 'P1', name: 'Priya Rao' }),
  person({ account: 'P2', name: 'Sam Okafor' }),
];

function wire(rows: OrganisationSession[], more: boolean): Uint8Array {
  return concatBytes(
    u32LE(rows.length),
    new Uint8Array([more ? 1 : 0]),
    ...rows.map((r) =>
      concatBytes(
        lp(utf8(r.account)),
        lp(utf8(r.session.sessionId)),
        lp(utf8(r.session.browserLabel ?? '')),
        lp(utf8('')),
        new Uint8Array([0]),
        u64LE(r.session.lastActiveUnix),
        u64LE(r.session.issuedAtUnix),
        new Uint8Array([r.session.isCurrent ? 1 : 0]),
      ),
    ),
  );
}

describe('the organisation’s signed-in browsers on the wire', () => {
  it('reads accounts, browsers and the more flag, and never an address', () => {
    const rows = [row('P1', 1), row('ME', 2, { isCurrent: true })];
    const parsed = parseOrganisationSessions(wire(rows, true));
    expect(parsed.more).toBe(true);
    expect(parsed.rows.map((r) => r.account)).toEqual(['P1', 'ME']);
    expect(parsed.rows[1].session.isCurrent).toBe(true);
    expect(parsed.rows.every((r) => r.session.addressClass === null)).toBe(true);
  });

  it('refuses trailing bytes', () => {
    expect(() => parseOrganisationSessions(concatBytes(wire([row('P1', 1)], false), new Uint8Array([9])))).toThrow(/trailing/);
  });
});

describe('Steward › Signed-in browsers', () => {
  it('finds by name or browser, and by person', () => {
    const rows = [row('P1', 1), row('P2', 2), row('P1', 3)];
    expect(filterBrowsers(rows, people, 'priya', null)).toHaveLength(2);
    expect(filterBrowsers(rows, people, 'safari', null).map((r) => r.account)).toEqual(['P2']);
    expect(filterBrowsers(rows, people, '', 'P2')).toHaveLength(1);
    expect(nameOf(people, 'GONE')).toBe('Someone no longer in People');
  });

  it('shows the first page of hundreds, with Show more, and Sign everyone else out', () => {
    const rows = Array.from({ length: 300 }, (_, i) => row(i % 2 ? 'P1' : 'P2', i));
    const out = html(createElement(BrowsersPage, { organisation: 'O', people, initial: { rows, more: false } }));
    expect(out.match(/>Sign out</g)?.length).toBe(BROWSERS_PAGE_SIZE);
    expect(out).toContain('Show 50 more');
    expect(out).toContain('300 of 300 browsers');
    expect(out).toContain('Sign everyone else out');
    expect(out).toContain('never where it is');
    expect(out).not.toMatch(/address/i);
  });

  it('marks your own browser and does not offer to sign out your other ones here', () => {
    const rows = [row('ME', 1, { isCurrent: true }), row('ME', 2), row('P1', 3)];
    const out = html(createElement(BrowsersPage, { organisation: 'O', people, initial: { rows, more: false } }));
    expect(out).toContain('This browser');
    expect(out).toContain('Yours: Your account › Signed-in browsers');
    expect(out.match(/>Sign out</g)?.length).toBe(1);
  });

  it('opened from a person: only theirs, and Sign them out everywhere here', () => {
    const rows = [row('P1', 1), row('P2', 2)];
    const out = html(createElement(BrowsersPage, { organisation: 'O', people, account: 'P1', initial: { rows, more: false }, onBack: noop }));
    expect(out).toContain('Priya Rao’s signed-in browsers');
    expect(out).toContain('Sign Priya Rao out everywhere here');
    expect(out).not.toContain('Sam Okafor');
  });

  it('asks for your own code before signing anyone out, and says they can sign in again', () => {
    const out = html(
      createElement(BrowsersPage, { organisation: 'O', people, initial: { rows: [row('P1', 1)], more: false }, endingFirst: { kind: 'everyone' } }),
    );
    expect(out).toContain('Your verification code');
    expect(endingWords({ kind: 'everyone' })).toContain('except you');
    expect(endingWords({ kind: 'person', account: 'P1', who: 'Priya Rao' })).toContain('every browser they have used here');
  });
});

describe('making an existing member a Steward', () => {
  it('offers Steward and the whole organisation in Give more access', () => {
    const out = html(
      createElement(PersonPage, {
        person: person(),
        folders: [folder('S1', 'LON1')],
        busy: false,
        error: null,
        notice: null,
        onBack: noop,
        onRemove: noop,
        onGive: noop,
        onWithdraw: noop,
        onOpenWaiting: noop,
        givingFirst: true,
        organisationName: 'Northwind',
      }),
    );
    expect(out).toContain('<option value="steward">Steward</option>');
    expect(out).not.toContain('not built yet');
  });

  it('offers Whole organisation only to the organisation’s Steward', () => {
    const page = (wholeOrganisation: boolean) => {
      const props = { person: person(), folders: [folder('S1', 'LON1')], busy: false, error: null, notice: null, onBack: noop, onRemove: noop, onGive: noop, onWithdraw: noop, onOpenWaiting: noop, givingFirst: true, givingAs: 'steward' as const, organisationName: 'Northwind', wholeOrganisation };
      return html(createElement(PersonPage, props));
    };
    expect(page(true)).toContain('Whole organisation (Northwind)');
    expect(page(false)).not.toContain('Whole organisation (Northwind)');
  });

  it('says a sole Steward’s appointment waits a day, and otherwise needs a second Steward', () => {
    expect(giveNote('steward', 'Priya', true)).toContain('24 hours after you sign');
    expect(giveNote('steward', 'Priya', false)).toContain('Another Steward must approve it in Waiting for you');
    expect(giveNote('draw', 'Priya', true)).toContain('at once');
  });

  it('counts the Stewards who could second it, as the server does', () => {
    expect(soleStewardAt(people, null)).toBe(true);
    const two = [...people, person({ account: 'P3', access: [access({ capability: 'steward', scopeId: null })] })];
    expect(soleStewardAt(two, null)).toBe(false);
    // Awaiting a second or suspended still counts: either could second it (grants::steward_count).
    const unseconded = [...people, person({ account: 'P3', access: [access({ capability: 'steward', scopeId: null, awaitingSecond: true })] })];
    expect(soleStewardAt(unseconded, null)).toBe(false);
    // A Steward of one folder cannot second a whole-organisation appointment, but can one there.
    const folderSteward = [...people, person({ account: 'P3', access: [access({ capability: 'steward', scopeId: 'S1' })] })];
    expect(soleStewardAt(folderSteward, null)).toBe(true);
    expect(soleStewardAt(folderSteward, 'S1')).toBe(false);
    expect(soleStewardAt(folderSteward, 'S2')).toBe(true);
    // Not started yet does not count.
    const later = [...people, person({ account: 'P3', access: [access({ capability: 'steward', scopeId: null, effectiveFromUnix: 4_000_000_000 })] })];
    expect(soleStewardAt(later, null)).toBe(true);
  });
});

describe('removing access given to the whole organisation', () => {
  it('is offered like any other row', () => {
    expect(whyNotRemovable(access({ scopeId: null, label: 'Northwind' }), false)).toBeNull();
  });
});

describe('Share › Invite someone new', () => {
  it('is one folder only: no Whole organisation and no Steward', () => {
    const out = html(
      createElement(InviteForm, { folders: [folder('S1', 'LON1')], organisationName: '', busy: false, error: null, onSubmit: noop, onCancel: noop, oneFolder: true, title: 'Invite someone new to LON1' }),
    );
    expect(out).toContain('Invite someone new to LON1');
    expect(out).not.toContain('Whole organisation');
    expect(out).not.toContain('<strong>Steward</strong>');
    expect(out).toContain('They see nothing else in the organisation');
  });
});
