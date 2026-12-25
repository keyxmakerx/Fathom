import { renderToStaticMarkup } from 'react-dom/server';
import { createElement } from 'react';
import { describe, expect, it } from 'vitest';

import { parseAiBlock } from '../../api/aiBlock';
import { AiBlockView } from './AiBlockSheet';

const bytes = (o: unknown) => new TextEncoder().encode(JSON.stringify(o));
const html = (blocked: boolean, mayClear: boolean) =>
  renderToStaticMarkup(
    createElement(AiBlockView, { state: parseAiBlock(bytes({ blocked, mayClear })), problem: null, busy: false, onSet: () => {} }),
  );

describe('the keep-from-AI sheet', () => {
  it('offers to keep an open design from AI', () => {
    expect(html(false, false)).toContain('Keep this design from AI');
  });
  it('lets only a Steward let AI read a kept design again', () => {
    expect(html(true, true)).toContain('Let AI read this design');
    const person = html(true, false);
    expect(person).not.toContain('Let AI read this design');
    expect(person).toContain('A Steward can let AI read this design again.');
  });
  it('refuses a reply that is not the two answers', () => {
    expect(() => parseAiBlock(bytes({ blocked: 'yes' }))).toThrow();
  });
});
