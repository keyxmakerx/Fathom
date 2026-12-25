import { describe, expect, it } from 'vitest';

import { STEWARD_RAIL, shownRail, type StewardGroup } from './stewardRail';

describe('the Steward list (ADR-0088)', () => {
  it('shows today’s pages in their groups, Work holding order types, the IP plan and mail', () => {
    const shown = shownRail({ waitingReady: true, organisationSteward: true });
    expect(shown.map((g) => g.heading)).toEqual(['People', 'Sites and devices', 'Work', 'Passwords and AI']);
    expect(shown.flatMap((g) => g.entries.map((e) => e.page))).toEqual(['people', 'teams', 'waiting', 'browsers', 'view-links', 'folders', 'firmware', 'device-reading', 'tags', 'log-shipping', 'pictures', 'order-types', 'ip-plan', 'mail', 'passwords', 'ai', 'ai-rules']);
  });

  it('hides nothing in the alpha and marks nothing Not finished: order types, the IP plan and mail are finished', () => {
    const entries = shownRail({ waitingReady: true, organisationSteward: true }).flatMap((g) => g.entries);
    expect(entries.filter((e) => e.notFinished).map((e) => e.page)).toEqual([]);
  });

  it('lists Signed-in browsers and View links after Waiting for you, for a Steward of the whole organisation only (#50)', () => {
    expect(shownRail({ waitingReady: true, organisationSteward: true })[0].entries.map((e) => e.page)).toEqual(['people', 'teams', 'waiting', 'browsers', 'view-links']);
    expect(shownRail({ waitingReady: true, organisationSteward: false })[0].entries.map((e) => e.page)).toEqual(['people', 'teams', 'waiting']);
  });

  it('leaves Waiting for you out until its count has loaded', () => {
    expect(shownRail({ waitingReady: false })[0].entries.map((e) => e.page)).toEqual(['people', 'teams']);
  });

  it('puts a page a thread has built in its fixed place', () => {
    const built: StewardGroup[] = STEWARD_RAIL.map((g) => ({ ...g, entries: g.entries.map((e) => (e.page === 'teams' ? { ...e, built: true } : e)) }));
    const shown = shownRail({ waitingReady: true, organisationSteward: true }, built);
    expect(shown[0].entries.map((e) => e.label)).toEqual(['People', 'Teams', 'Waiting for you', 'Signed-in browsers', 'View links']);
    expect(shown.map((g) => g.heading)).toEqual(['People', 'Sites and devices', 'Work', 'Passwords and AI']);
  });

  it('names every page once', () => {
    const pages = STEWARD_RAIL.flatMap((g) => g.entries.map((e) => e.page));
    expect(new Set(pages).size).toBe(pages.length);
  });

  it('shows a Steward of one folder only the pages the server lets them use', () => {
    // The server refuses these to anyone but the organisation's Steward (`grants::is_steward` or
    // `authorise(None, Steward)`); `tests/teams.rs` pins this list to the server's checks.
    const organisationOnly = STEWARD_RAIL.flatMap((g) => g.entries.filter((e) => e.organisationOnly).map((e) => e.page));
    expect(organisationOnly).toEqual(['browsers', 'view-links', 'firmware', 'device-reading', 'tags', 'log-shipping', 'pictures', 'order-types', 'mail', 'ai-rules']);
    const shown = shownRail({ waitingReady: true });
    expect(shown.flatMap((g) => g.entries.map((e) => e.page))).toEqual(['people', 'teams', 'waiting', 'folders', 'ip-plan', 'passwords', 'ai']);
    expect(shown.map((g) => g.heading)).toEqual(['People', 'Sites and devices', 'Work', 'Passwords and AI']);
  });
});
