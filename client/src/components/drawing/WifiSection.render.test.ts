import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { createSketchDevice } from '../../document/commands';
import { setDeviceField } from '../../document/edit';
import { emptyDocument, parseNodeId, type Document } from '../../document/model';
import { addWifiNetwork, wifiNetworks, wifiOfDevice, type WifiPatch } from '../../document/wifi';
import type { EditorActions } from './contract';
import { WIFI_VAULT_WORDS, WifiForm, WifiSection, draftOf, patchOf, wifiMeta } from './WifiSection';

const NOW = 1_700_000_000_000;
let tick = 0;
const at = () => ({ actor: '01HF7YAT000000000000000007', now: NOW + ++tick });

function design(role: string | null): { doc: Document; ap: string; other: string } {
  let doc = createSketchDevice(emptyDocument(), at());
  doc = createSketchDevice(doc, at());
  const [ap, other] = doc.nodes.filter((n) => parseNodeId(n.id).kind === 'Device').map((n) => n.id);
  if (role !== null) doc = setDeviceField(doc, ap, 'role', role, at());
  return { doc, ap, other };
}

function render(doc: Document, id: string, canWrite: boolean): string {
  const actions: EditorActions = { wifi: { wifiOf: (x) => wifiOfDevice(doc, x), onWifi: canWrite ? async () => undefined : undefined } };
  return renderToStaticMarkup(createElement(WifiSection, { deviceId: id, actions }));
}

describe("the device panel's Wi-Fi section (MOD-10)", () => {
  it('lists what an access point broadcasts: name, VLAN, bands, security, with its tick, open', () => {
    const { doc, ap } = design('access_point');
    const next = addWifiNetwork(doc, { ssid: 'HomeNet', vlan: 30, bands: ['ghz5', 'ghz6'], security: 'wpa3_personal', broadcastFrom: ap }, at());
    const html = render(next, ap, true);
    expect(html).toContain('HomeNet');
    expect(html).toContain('VLAN 30 · 5, 6 GHz · WPA3 personal');
    expect(html).toContain('1 network');
    expect(html).toMatch(/<details[^>]* open=""/);
    expect(html).toContain('checked=""');
    expect(html).toContain('Add a network');
    expect(html).toContain(WIFI_VAULT_WORDS);
  });

  it('is folded for a server with none, but still offers to add one', () => {
    const { doc, ap } = design('server');
    const html = render(doc, ap, true);
    expect(html).not.toMatch(/<details[^>]* open=""/);
    expect(html).toContain('none');
    expect(html).toContain('Add a network');
  });

  it('opens for a router or a firewall with none, and for a server that broadcasts one', () => {
    const router = design('router');
    expect(render(router.doc, router.ap, true)).toMatch(/<details[^>]* open=""/);
    const server = design('server');
    const next = addWifiNetwork(server.doc, { ssid: 'hostapd', broadcastFrom: server.ap }, at());
    expect(render(next, server.ap, true)).toMatch(/<details[^>]* open=""/);
  });

  it("offers another access point's network to tick, unticked", () => {
    const { doc, ap, other } = design('access_point');
    const next = addWifiNetwork(doc, { ssid: 'Guest', broadcastFrom: other }, at());
    const html = render(next, ap, true);
    expect(html).toContain('Also in this design');
    expect(html).toContain('Guest');
    expect(html).not.toContain('checked=""');
  });

  it('shows a reader what is broadcast, with nothing to change, and nothing at all when nothing is', () => {
    const { doc, ap } = design('access_point');
    expect(render(doc, ap, false)).toBe('');
    const html = render(addWifiNetwork(doc, { ssid: 'HomeNet', broadcastFrom: ap }, at()), ap, false);
    expect(html).toContain('HomeNet');
    expect(html).toContain('disabled=""');
    expect(html).not.toContain('Add a network');
    expect(html).not.toContain('>Edit<');
  });

  it('draws nothing for a device the design does not have', () => {
    expect(render(design('router').doc, 'device:01HF7YAT00000000000000NONE', true)).toBe('');
  });
});

describe('the add form', () => {
  const form = renderToStaticMarkup(createElement(WifiForm, { initial: null, submit: 'Add network', busy: false, onSubmit: () => undefined, onCancel: () => undefined }));
  it('asks for the name, VLAN, bands, security, hidden and a note, and says where the passphrase goes', () => {
    for (const word of ['Name (SSID)', 'VLAN', '2.4 GHz', '5 GHz', '6 GHz', 'Security', 'WPA2/WPA3 personal', 'Hidden', 'Note', 'Add network']) expect(form).toContain(word);
    expect(form).toContain('The passphrase is never stored here. Keep it in the vault.');
    expect(form).not.toMatch(/passphrase["']? *(type|name|id)/i);
    expect(form).not.toContain('type="password"');
  });
});

describe('what an edit sends', () => {
  it('a new network sends its name and what was filled in', () => {
    const d = { ...draftOf(), ssid: 'HomeNet', vlan: '30', bands: ['ghz5'], hidden: true };
    expect(patchOf(d, null)).toEqual({ ssid: 'HomeNet', vlan: 30, bands: ['ghz5'], hidden: true } satisfies WifiPatch);
  });

  it('an edit sends only what changed, so an old name is not written again', () => {
    const { doc, ap } = design('access_point');
    const next = addWifiNetwork(doc, { ssid: 'HomeNet', vlan: 30, broadcastFrom: ap }, at());
    const view = wifiNetworks(next)[0];
    const from = draftOf(view);
    expect(patchOf({ ...from, vlan: '40' }, from)).toEqual({ vlan: 40 });
    expect(patchOf({ ...from, vlan: '' }, from)).toEqual({ vlan: null });
    expect(patchOf(from, from)).toEqual({});
  });

  it('puts the facts in a line', () => {
    expect(wifiMeta({ vlan: null, bands: [], security: null, hidden: false })).toBe('');
    expect(wifiMeta({ vlan: 10, bands: ['ghz24'], security: 'open', hidden: true })).toBe('VLAN 10 · 2.4 GHz · Open · hidden');
    // The IP plan's name, beside the number (sign-off r-mod10-wifi).
    expect(wifiMeta({ vlan: 10, bands: [], security: null, hidden: false }, new Map([[10, 'Staff']]))).toBe('VLAN 10 · Staff');
  });
});
