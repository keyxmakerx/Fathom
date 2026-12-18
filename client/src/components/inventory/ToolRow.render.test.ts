import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { ToolRow } from './ToolRow';

const noop = () => {};
const render = (over: Partial<Parameters<typeof ToolRow>[0]> = {}) =>
  renderToStaticMarkup(createElement(ToolRow, { lens: 'cables', onLensChange: noop, find: createElement('div', { className: 'find-stand-in' }, 'Find'), ...over }));

describe('Inventory\'s tool row (r116)', () => {
  it('holds the same five lenses as every view, at the left before Find (UI review r1, ui-r1-editor-lens)', () => {
    const html = render();
    for (const word of ['Cables', 'Links', 'Routing', 'Power', 'Owner']) expect(html).toContain(`>${word}<`);
    expect(html.indexOf('>Cables<')).toBeLessThan(html.indexOf('find-stand-in'));
    expect(html.indexOf('>Links<')).toBeLessThan(html.indexOf('>Routing<'));
  });

  it('greys Links, which changes nothing in the lists, and says why on hover', () => {
    const html = render();
    const links = /<button[^>]*data-testid="lens-links"[^>]*>/.exec(html)?.[0] ?? '';
    expect(links).toContain('aria-disabled="true"');
    expect(links).toContain('shell-lens--off');
    expect(links).toContain('Diagram view');
    const power = /<button[^>]*data-testid="lens-power"[^>]*>/.exec(html)?.[0] ?? '';
    expect(power).not.toContain('aria-disabled');
  });

  it('has no Back until there is a page to go back from, and then it says just "Back"', () => {
    expect(render()).not.toContain('Back');
    const html = render({ back: { word: 'Devices', onBack: noop } });
    expect(html).toContain('</span> Back</button>');
    expect(html).toContain('title="Back to Devices"');
    expect(html.indexOf('data-testid="inv-back"')).toBeLessThan(html.indexOf('find-stand-in'));
  });

  it('on the Sheet (no Find) the lens is still here', () => {
    const html = render({ find: undefined });
    expect(html).toContain('>Routing<');
    expect(html).not.toContain('find-stand-in');
  });
});

describe('the lens group on the canvas (UI review r1, ui-r1-editor-lens)', () => {
  it('shows the same five, Owner greyed with where it does show (Power draws on the canvas since MOD-7)', async () => {
    const { LensGroup } = await import('../shell/CanvasBar');
    const html = renderToStaticMarkup(createElement(LensGroup, { place: 'racks', lens: 'cables', onLensChange: noop }));
    const order = [...html.matchAll(/data-testid="lens-(\w+)"/g)].map((m) => m[1]);
    expect(order).toEqual(['cables', 'links', 'routing', 'power', 'owner']);
    const power = /<button[^>]*data-testid="lens-power"[^>]*>/.exec(html)?.[0] ?? '';
    expect(power).not.toContain('aria-disabled="true"');
    for (const off of ['owner']) {
      const button = new RegExp(`<button[^>]*data-testid="lens-${off}"[^>]*>`).exec(html)?.[0] ?? '';
      expect(button).toContain('aria-disabled="true"');
      expect(button).toContain('Inventory and the Sheet');
    }
    expect(/<button[^>]*data-testid="lens-links"[^>]*>/.exec(html)?.[0]).not.toContain('aria-disabled');
  });
});
