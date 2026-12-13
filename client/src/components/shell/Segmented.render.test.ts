import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { ArrangementSwitch } from '../drawing/ArrangementSwitch';
import { LOOKS, LOOK_LABEL } from '../drawing/look';
import { Segmented } from './Segmented';

const noop = () => {};

describe('a few choices in one frame (Segmented)', () => {
  it('lights only the chosen one and names the group', () => {
    const html = renderToStaticMarkup(createElement(Segmented<(typeof LOOKS)[number]>, { label: 'Look', testId: 'phone-look', options: LOOKS, words: LOOK_LABEL, value: 'diagram', onChange: noop }));
    expect(html).toContain('aria-label="Look"');
    expect(html).toMatch(/data-testid="phone-look-rack"[^>]*>Rack</);
    expect(/<button[^>]*aria-pressed="true"[^>]*>([^<]*)</.exec(html)?.[1]).toBe('Diagram');
    expect(html.match(/shell-lens--on/g)?.length).toBe(1);
  });

  it('keeps the arrangement switch\'s test ids and its words', () => {
    const html = renderToStaticMarkup(createElement(ArrangementSwitch, { value: 'by_network', onChange: noop }));
    expect(html).toContain('data-testid="arrangement-switch"');
    expect(html).toMatch(/data-testid="arrangement-by_cable"[^>]*>By cable</);
    expect(/<button[^>]*aria-pressed="true"[^>]*>([^<]*)</.exec(html)?.[1]).toBe('By network');
  });
});
