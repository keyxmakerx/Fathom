// ADR-0093 decision 5: the device panel's Virtual addresses section. Render-to-string.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { NOW, estate } from '../../document/firmwareFixture';
import { addVirtualServer } from '../../document/loadBalancers';
import type { Document } from '../../document/model';
import { RoutingContext } from './RoutingTab';
import { VirtualAddressesSection } from './VirtualAddressesSection';

const section = (doc: Document, deviceId: string, role: string | null, canDraw = true) =>
  renderToStaticMarkup(
    createElement(RoutingContext.Provider, { value: { lit: false, doc, applyDocChange: canDraw ? () => undefined : undefined } }, createElement(VirtualAddressesSection, { deviceId, role })),
  );

describe('the Virtual addresses section', () => {
  it('shows on a load balancer only', () => {
    const { doc, ids } = estate();
    expect(section(doc, ids.fw1, 'firewall')).toBe('');
    const out = section(doc, ids.fw1, 'load_balancer');
    expect(out).toContain('Virtual addresses');
    expect(out).toContain('none yet');
    expect(out).toContain('Add virtual address');
  });

  it('lists a virtual server with its pool, members and source address', () => {
    const { doc, ids } = estate();
    const made = addVirtualServer(doc, ids.fw1, { name: 'web-443', address: '10.1.1.10', port: '443', protocol: 'tcp', enabled: false, translation: 'none', members: '10.50.0.21:443\n10.50.0.22:443' }, { now: NOW + 1 });
    const out = section(made.doc, ids.fw1, 'load_balancer');
    expect(out).toContain('web-443');
    expect(out).toContain('10.1.1.10 port 443 (TCP)');
    expect(out).toContain('disabled');
    expect(out).toContain('pool web-443 · 2 members');
    expect(out).toContain('10.50.0.21:443, 10.50.0.22:443');
    expect(out).toContain('servers must route replies back through it');
    expect(out).toContain('Edit');
  });

  it('offers no change to someone who may not draw', () => {
    const { doc, ids } = estate();
    const made = addVirtualServer(doc, ids.fw1, { name: 'web-443', address: '10.1.1.10', port: '443', protocol: 'tcp', enabled: true, translation: 'automap', members: '' }, { now: NOW + 1 });
    const out = section(made.doc, ids.fw1, 'load_balancer', false);
    expect(out).not.toContain('Add virtual address');
    expect(out).not.toContain('>Edit<');
    expect(out).toContain('no members yet');
  });
});
