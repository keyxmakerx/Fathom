import { renderToStaticMarkup } from 'react-dom/server';
import { createElement } from 'react';
import { describe, expect, it } from 'vitest';

import { ApiRefusal } from './errors';
import { openViewLink, parseViewLink, viewLinkShows, viewTokenFromLocation, type ViewLink } from './viewLinks';
import { viewLinkSummary } from '../share/ViewLinkSection';
import { ViewLinksView, viewLinkState } from '../components/organisation/ViewLinksPage';
import { isViewPath, viewLinkLine, ViewLinkPage } from '../components/viewLink/ViewLinkPage';
import { SCRIPT_EXAMPLE } from './ai';

const TOKEN = `vl_${'a1'.repeat(32)}`;

const LINK: ViewLink = {
  id: '01JZ0000000000000000000001',
  design: '01JZ0000000000000000000002',
  designName: 'Leeds office',
  designVersion: 4,
  madeBy: '01JZ0000000000000000000003',
  madeByName: 'Jo Kim',
  madeAt: 1_765_400_000,
  expiresAt: 1_765_400_000 + 7 * 86_400,
  endedAt: null,
  endedByName: null,
  addresses: true,
  notes: false,
  opens: 3,
  lastOpenedAt: 1_765_450_000,
  live: true,
};

describe('view links (#50)', () => {
  it('reads the token from /view#vl_… only, and only in its own shape', () => {
    expect(viewTokenFromLocation({ pathname: '/view', hash: `#${TOKEN}` })).toBe(TOKEN);
    expect(viewTokenFromLocation({ pathname: '/view/', hash: `#${TOKEN}` })).toBe(TOKEN);
    expect(viewTokenFromLocation({ pathname: '/invite', hash: `#${TOKEN}` })).toBeNull();
    expect(viewTokenFromLocation({ pathname: '/view', hash: `#${TOKEN.toUpperCase()}` })).toBeNull();
    expect(viewTokenFromLocation({ pathname: '/view', hash: '#vl_00' })).toBeNull();
    expect(isViewPath('/view')).toBe(true);
    expect(isViewPath('/viewer')).toBe(false);
  });

  it('opens with the token in the body, never the address, and sends no referrer or credentials', async () => {
    let seen: { url: string; init: RequestInit } | null = null;
    const fake = (async (url: string, init: RequestInit) => {
      seen = { url, init };
      return new Response(
        JSON.stringify({ name: 'Leeds office', madeAt: 1, expiresAt: 2, addresses: false, notes: true, withheld: 1, models: [], design: 'x' }),
        { status: 200 },
      );
    }) as unknown as typeof fetch;
    const opened = await openViewLink(TOKEN, fake);
    expect(seen!.url).toBe('/view-links/open');
    expect(seen!.url).not.toContain(TOKEN);
    expect(String(seen!.init.body)).toBe(`{"token":"${TOKEN}"}\n`);
    expect(seen!.init.credentials).toBe('omit');
    expect(seen!.init.referrerPolicy).toBe('no-referrer');
    expect(opened.name).toBe('Leeds office');
    expect(opened.withheld).toBe(1);
  });

  it("carries the server's own sentence when a link no longer opens", async () => {
    const gone = (async () => new Response('This link has expired.\n', { status: 410 })) as unknown as typeof fetch;
    await expect(openViewLink(TOKEN, gone)).rejects.toEqual(new ApiRefusal(410, 'This link has expired.', null));
  });

  it('says what a link shows and where it stands in words', () => {
    expect(viewLinkShows({ addresses: false, notes: false })).toBe('Layout only');
    expect(viewLinkShows({ addresses: true, notes: true })).toBe('Layout, addresses and notes');
    expect(viewLinkSummary(LINK)).toMatch(/^Layout and addresses · made by Jo Kim · opened 3 times · ends /);
    expect(viewLinkState({ ...LINK, live: false, endedAt: 1_765_500_000, endedByName: 'Sam' })).toMatch(/^Ended .* by Sam$/);
    expect(viewLinkLine({ madeAt: LINK.madeAt, expiresAt: LINK.expiresAt, addresses: false, notes: false })).toMatch(
      /^A view-only snapshot from .*\. Layout only\. The link stops working on .*\.$/,
    );
  });

  it('refuses a list row that is missing a field', () => {
    expect(() => parseViewLink({ ...LINK, opens: undefined })).toThrow(/opens/);
  });

  it('Steward › View links: the switch, every link, and End only on a live one', () => {
    const html = renderToStaticMarkup(
      createElement(ViewLinksView, {
        data: { allowed: true, defaultDays: 7, maxDays: 30, links: [LINK, { ...LINK, id: 'x', live: false, endedAt: 1_765_500_000, endedByName: 'Sam' }] },
        organisationName: 'Acme',
        busy: false,
        onAllow: () => {},
        onEnd: () => {},
      }),
    );
    expect(html).toContain('Allow view links in Acme');
    expect(html).toContain('1 open now, 2 in all');
    expect(html.match(/>End</g)?.length).toBe(1);
    expect(html).not.toContain(TOKEN);
  });

  it('the viewer page says so plainly when the address is not a whole link', () => {
    const html = renderToStaticMarkup(createElement(ViewLinkPage, { location: { pathname: '/view', hash: '#vl_12' } }));
    expect(html).toContain('This address is not a whole view link');
    expect(html).toContain('View only');
  });

  it("the API example only uses the helper's own signed calls under /ai/v1", () => {
    for (const line of SCRIPT_EXAMPLE.split('\n').filter((l) => l.includes('fathom-ai.mjs'))) {
      expect(line).toMatch(/node fathom-ai\.mjs (get|post) \/ai\/v1\//);
    }
  });
});
