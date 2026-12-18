import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { ApiRefusal } from '../../api/errors';
import { refusalWords } from './useSharedViews';
import { ViewRow, viewMenuItems, type ViewActions } from './ViewRow';
import type { SavedView } from './views';

const noop = () => {};
const actions: ViewActions = { remove: noop, rename: noop, share: noop };
const view = (over: Partial<SavedView>): SavedView => ({ id: 'v', kind: 'parts', name: 'Overdue', q: 'x', sorts: [], who: 'Mine', ...over });
const labels = (v: SavedView, a: ViewActions = actions) => viewMenuItems(v, a, noop).map((i) => i.label);

describe('a saved view\'s ⋯ menu (INV-1)', () => {
  it('offers a view of mine Share, Rename and Remove; Share only to someone who can Draw', () => {
    expect(labels(view({}))).toEqual(['Share with everyone', 'Rename', 'Remove']);
    expect(labels(view({}), { remove: noop, rename: noop })).toEqual(['Rename', 'Remove']);
  });

  it('offers a shared view Rename and Remove only when the server says this person may', () => {
    expect(labels(view({ who: 'Shared', mayChange: true }))).toEqual(['Rename', 'Remove']);
    expect(labels(view({ who: 'Shared', mayChange: false }))).toEqual([]);
    expect(labels(view({ who: 'Pinned' }))).toEqual([]);
  });

  it('draws the ⋯ only where there is something to offer, and says who a view is for', () => {
    const mine = renderToStaticMarkup(createElement('ul', null, createElement(ViewRow, { view: view({}), active: false, count: '3', onOpen: noop, actions })));
    expect(mine).toContain('aria-label="More for the view Overdue"');
    expect(mine).toContain('>Mine<');
    const theirs = renderToStaticMarkup(createElement('ul', null, createElement(ViewRow, { view: view({ who: 'Shared', mayChange: false }), active: false, count: '3', onOpen: noop, actions })));
    expect(theirs).not.toContain('More for the view');
    expect(theirs).toContain('>Shared<');
  });

  it('says a refusal in words', () => {
    expect(refusalWords(new ApiRefusal(403, 'no', null), 'share')).toMatch(/needs Draw/);
    expect(refusalWords(new ApiRefusal(403, 'no', null), 'change')).toMatch(/Only the person who shared it, or a Steward/);
    expect(refusalWords(new ApiRefusal(404, 'no', null), 'change')).toMatch(/has gone/);
    expect(refusalWords(new Error('x'), 'share')).toMatch(/could not be shared/);
  });
});
