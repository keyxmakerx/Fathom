import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { EstateHit } from '../../api/estate';
import { parseEstate } from '../../api/estate';
import { rowOf, type WifiList, type WifiRow } from '../../api/wifi';
import { IpPlanView, type IpPlanViewProps } from './IpPlanPage';
import { planVlanNames, vlanWithName, type PlanRecord } from '../../api/ipPlan';
import { WifiTabView, type WifiLoad } from './WifiTab';

const plan = (kind: PlanRecord['kind'], fields: PlanRecord['fields']): PlanRecord => ({ id: `r${kind}${JSON.stringify(fields)}`, kind, version: 1, fields, lapsed: false, addresses: null, usable: null });
import { groupByVlan } from './wifiModel';

const row = (ssid: string, vlan: number | null, over: Partial<WifiRow> = {}): WifiRow => ({
  design: 'design-1',
  designName: 'Home',
  element: `wifi-network:${ssid}`,
  open: 'chassis:ap',
  ssid,
  vlan,
  bands: [],
  security: '',
  hidden: false,
  aps: 1,
  apNames: 'ap-hall',
  ...over,
});

const ready = (rows: WifiRow[], over: Partial<WifiList> = {}): WifiLoad => ({ status: 'ready', value: { rows, designs: 2, behind: 0, truncated: false, ...over } });
const view = (load: WifiLoad) => renderToStaticMarkup(createElement(WifiTabView, { load }));

describe('Steward › IP plan › Wi-Fi tab (MOD-10)', () => {
  it('groups networks by VLAN, lowest first, with no VLAN last, and says what each is', () => {
    const html = view(
      ready([
        row('Guest', 20, { bands: ['ghz24', 'ghz5'], security: 'wpa2_personal', aps: 3, designName: 'Branch' }),
        row('Lab', null),
        row('Staff', 10, { bands: ['ghz5', 'ghz6'], security: 'wpa3_enterprise', hidden: true }),
        row('Guest2', 20),
      ]),
    );
    expect(html.indexOf('VLAN 10')).toBeLessThan(html.indexOf('VLAN 20'));
    expect(html.indexOf('VLAN 20')).toBeLessThan(html.indexOf('No VLAN stated'));
    expect(html).toContain('2 networks');
    expect(html).toContain('2.4, 5 GHz · WPA2 personal');
    expect(html).toContain('5, 6 GHz · WPA3 enterprise · hidden');
    expect(html).toContain('3 APs');
    expect(html).toContain('1 AP');
    expect(html).toContain('Branch');
    expect(html).toContain('Looked in 2 designs you can open.');
  });

  it('names each VLAN as the IP plan does, beside its number (sign-off r-mod10-wifi)', () => {
    const names = planVlanNames([
      plan('vlan', { vid: '20', name: 'Guest' }),
      plan('vlan', { vid: '30', name: 'Home' }),
      plan('vlan', { vid: '30', name: 'Family' }),
      plan('vlan_group', { name: 'Site A' }),
    ]);
    const html = renderToStaticMarkup(createElement(WifiTabView, { load: ready([row('Guest', 20), row('HomeNet', 30), row('Lab', 40)]), vlanNames: names }));
    expect(html).toContain('VLAN 20 · Guest');
    expect(html).toContain('VLAN 30 · Family / Home');
    expect(html).toMatch(/VLAN 40 </);
    expect(vlanWithName(40, names)).toBe('VLAN 40');
  });

  it('says where networks are added when there are none, and that the passphrase is not kept', () => {
    const html = view(ready([]));
    expect(html).toContain('No Wi-Fi networks yet.');
    expect(html).toContain('Wi-Fi section of its panel');
    expect(html).toContain('The passphrase is never stored here. Keep it in the vault.');
    expect(html).not.toContain('Add network');
  });

  it('says a design is still being brought up to date, and a network with no access point yet', () => {
    const html = view(ready([row('New', 30, { aps: 0, apNames: '' })], { behind: 1 }));
    expect(html).toContain('no AP yet');
    expect(html).toContain('still being brought up to date');
  });

  it('shows loading and a refusal in words', () => {
    expect(view({ status: 'loading' })).toContain('Loading');
    expect(view({ status: 'error', message: 'Not allowed.' })).toContain('Not allowed.');
  });

  it('is a tab of the IP plan page, opened by the page', () => {
    const noop = async () => {
      throw new Error('not in a render test');
    };
    const props: IpPlanViewProps = {
      plan: { records: [], today: '2026-12-11' },
      folders: [],
      names: new Map(),
      you: null,
      onSave: noop,
      onDelete: noop,
      onLook: noop,
      onTake: noop,
      onDownload: () => undefined,
      wifiTab: createElement('div', { 'data-testid': 'wifi-body' }, 'WIFI BODY'),
    };
    const on = renderToStaticMarkup(createElement(IpPlanView, { ...props, initialTab: 'wifi' }));
    expect(on).toContain('data-testid="ip-plan-tab-wifi"');
    expect(on).toContain('WIFI BODY');
    const without = renderToStaticMarkup(createElement(IpPlanView, { ...props, wifiTab: undefined }));
    expect(without).not.toContain('ip-plan-tab-wifi');
  });
});

describe('reading the estate answer for it', () => {
  const body = (hits: unknown[]) => new TextEncoder().encode(JSON.stringify({ hits, designs: 1, behind: 0 }));
  it('keeps the VLAN, bands, security and counts a Wi-Fi row carries', () => {
    const [hit] = parseEstate(
      body([{ design: 'd', designName: 'Home', element: 'wifi-network:1', open: 'chassis:9', kind: 'wifi', name: 'HomeNet', device: 'ap-hall, ap-loft', wifi: { vlan: '30', bands: ['ghz5'], security: 'wpa3_personal', hidden: true, aps: 2 } }]),
    ).hits;
    expect(rowOf(hit as EstateHit)).toEqual({
      design: 'd',
      designName: 'Home',
      element: 'wifi-network:1',
      open: 'chassis:9',
      ssid: 'HomeNet',
      vlan: 30,
      bands: ['ghz5'],
      security: 'wpa3_personal',
      hidden: true,
      aps: 2,
      apNames: 'ap-hall, ap-loft',
    });
  });

  it('reads a network with nothing stated as no VLAN', () => {
    const [hit] = parseEstate(body([{ design: 'd', element: 'e', kind: 'wifi', name: 'X', wifi: { vlan: '', bands: [], security: '', hidden: false, aps: 0 } }])).hits;
    expect(rowOf(hit).vlan).toBeNull();
  });

  it('groups equal VLANs together and orders names inside', () => {
    const g = groupByVlan([row('b', 5), row('a', 5), row('z', null), row('c', 1)]);
    expect(g.map((x) => x.vlan)).toEqual([1, 5, null]);
    expect(g[1].rows.map((r) => r.ssid)).toEqual(['a', 'b']);
  });
});
