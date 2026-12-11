import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { rack } from '../../document/powerFixture';
import { PowerSection } from './PowerSection';
import { RoutingContext } from './RoutingTab';

function render(id: string, doc = rack().doc): string {
  return renderToStaticMarkup(createElement(RoutingContext.Provider, { value: { lit: false, doc } }, createElement(PowerSection, { id })));
}

describe('the device panel says what powers a device and what a UPS feeds (MOD-7)', () => {
  it('says a switch is on UPS-1 through PDU-A outlet 3, single-fed', () => {
    const r = rack();
    const html = render(r.sw.id, r.doc);
    expect(html).toContain('On UPS-1 · single-fed');
    expect(html).toContain('UPS-1');
    expect(html).toContain('PDU-A');
    expect(html).toContain('outlet 3');
    expect(html).toContain('not cabled to power');
  });

  it('lists what a UPS feeds, and says the Power lens greys the rest', () => {
    const r = rack();
    const html = render(r.ups.id, r.doc);
    expect(html).toContain('Feeds 3 devices');
    expect(html).toContain('core-sw1');
    expect(html).toContain('through PDU-A');
    expect(html).toContain('The Power lens greys everything this UPS does not feed.');
    expect(html).not.toContain('On no UPS');
  });

  it('draws nothing for a device with no power inlets and no power role', () => {
    const r = rack();
    const html = render('device:00000000000000000000000000', r.doc);
    expect(html).toBe('');
  });
});
