import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { ConsoleRail, consoleSections } from './ConsoleRail';

// The console's section list (ADR-0068 point 5, ADR-0108). Render-to-string, per `SignIn.render.test.ts`.

describe('the console section list', () => {
  it('opens on Health, and offers Invitations only once something was minted', () => {
    expect(consoleSections({})).toEqual(['health', 'accounts', 'security', 'history', 'engines', 'firmware', 'ai', 'server', 'mail']);
    expect(consoleSections({ anyMinted: true })).toEqual(['health', 'accounts', 'issued', 'security', 'history', 'engines', 'firmware', 'ai', 'server', 'mail']);
  });

  it('marks exactly the current section, and shows what waits', () => {
    const html = renderToStaticMarkup(
      createElement(ConsoleRail, { current: 'accounts', onSelect: () => {}, marks: { healthAttention: true, accountsWaiting: 2, openFlags: 1 } }),
    );
    expect(html).toContain('What it runs');
    expect((html.match(/aria-current="page"/g) ?? []).length).toBe(1);
    expect(html).toMatch(/org-rail__item org-rail__item--on"[^>]*data-testid="console-tab-accounts"/);
    expect(html).toContain('side-rail__dot');
    expect(html).toMatch(/side-rail__count[^>]*>2</);
    expect(html).toContain('Accounts (2 waiting)');
  });
});
