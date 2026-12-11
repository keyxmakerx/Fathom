import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { NOT_FINISHED, NotFinishedMark, NotFinishedPage } from './NotFinished';

describe('the Not finished mark', () => {
  it('is the same two words everywhere', () => {
    expect(NOT_FINISHED).toBe('Not finished');
    expect(renderToStaticMarkup(createElement(NotFinishedMark))).toContain('>Not finished</span>');
  });

  it('puts the mark and a plain sentence first, then what is there and what is not', () => {
    const html = renderToStaticMarkup(createElement(NotFinishedPage, { title: 'Mail', works: ['a'], missing: ['b'] }));
    expect(html.indexOf('Not finished')).toBeLessThan(html.indexOf('What is there'));
    expect(html).toContain('What is not there yet');
    expect(html).not.toContain('<button');
  });
});
