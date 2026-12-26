import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { ReviewRow } from '../../document/netbirdReview';
import { NetBirdReviewView, leftOutWords } from './NetBirdRead';

const noop = () => undefined;
const row = (over: Partial<ReviewRow>): ReviewRow => ({ key: 'k', kind: 'group', state: 'new', thing: 'staff', sub: '', says: '1 peer', design: 'Not in the design', writes: true, ticked: true, needs: [], ...over });

describe('the NetBird review', () => {
  it('shows each kind in its own table, with Gone unticked and an unmatched row with nothing to tick', () => {
    const rows = [
      row({ key: 'group:staff' }),
      row({ key: 'gone:group:G', state: 'gone', thing: 'retired', ticked: false }),
      row({ key: 'peer:p3', kind: 'peer', state: 'unmatched', thing: 'ghost', writes: false, ticked: false, design: 'No drawn device matches by id, address or whole hostname.' }),
    ];
    const html = renderToStaticMarkup(
      createElement(NetBirdReviewView, { host: 'NetBird Cloud', rows, routes: null, leftOut: [], canDraw: true, ticked: new Set(['group:staff']), onFlip: noop, onAccept: noop, refusal: '' }),
    );
    expect(html).toContain('Accept 1 ticked');
    expect(html).toContain('data-testid="nb-group-peer"');
    expect(html).toContain('data-testid="nb-group-group"');
    expect(html).toContain('aria-label="Remove retired from the design"');
    expect(html).toContain('Nothing to change');
    expect(html).toContain('Not matched');
    expect(html).toContain('“Gone” is never ticked for you.');
    // Only the ticked row counts; the Gone row is not ticked.
    expect(html.match(/checked=""/g)?.length).toBe(1);
  });

  it('says what was left out, counted, and what could not be read', () => {
    const words = leftOutWords({
      notModelled: { 'rules that are not accept': 2, 'texts cut to 128 characters': 1 },
      drops: 1,
      withheld: 2,
      incomplete: ['networks', 'resources of n1'],
      failed: { 'resources of n1': { code: 'not_allowed' } },
    });
    expect(words).toEqual([
      '2 rules that are not accept',
      '1 texts cut to 128 characters',
      '1 text that looked like a secret was dropped by the reader',
      '2 texts were withheld by the server',
      'resources of n1 could not be read',
      'networks was cut short, so nothing there is marked Gone',
    ]);
  });

  it('offers no Accept to someone who cannot draw', () => {
    const html = renderToStaticMarkup(createElement(NetBirdReviewView, { host: 'h', rows: [row({})], routes: 3, leftOut: [], canDraw: false, ticked: new Set<string>(), onFlip: noop, onAccept: noop, refusal: '' }));
    expect(html).not.toContain('nb-accept');
    expect(html).toContain('3 routes read, not drawn');
  });
});
