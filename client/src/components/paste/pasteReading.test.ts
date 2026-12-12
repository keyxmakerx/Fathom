// MOD-9 (#413) through the real module (`bash scripts/build-wasm.sh` first): a sanitised
// OPNsense config.xml with every credential at the length a box writes it, pasted the way
// a person pastes it. The card lists the addresses, routes and rule counts the engine
// bound, and nothing pasted that the gate should have destroyed is in the preview, the
// design or its saved bytes (CLAUDE.md rules 2 and 4).
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { beforeAll, describe, expect, it } from 'vitest';

import { emptyDocument } from '../../document/model';
import { writePlain } from '../../document/plain';
import { Engine } from '../../engine/engine';
import { Mirror } from '../../engine/mirror';
import { treeDictionaries } from '../../engine/treeDictionaries';
import { fileLoader } from '../../engine/wasm';
import { destroyedText, OTHER_VALUES_LABEL, previewPaste } from './pasteConfig';
import { PasteCard } from './PasteCard';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WASM_PATH = path.resolve(HERE, '../../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} missing: run \`bash scripts/build-wasm.sh\` first.`);
const SAMPLE = path.resolve(HERE, '../../../../corpus/dict/opnsense/samples/config-xml-full.xml');
const XML = readFileSync(SAMPLE, 'utf8');

/** Every text content of `<tag>…</tag>` in the sample. */
function texts(tag: string): string[] {
  const out: string[] = [];
  const re = new RegExp(`<${tag}>([^<]+)</${tag}>`, 'g');
  for (let m = re.exec(XML); m !== null; m = re.exec(XML)) out.push(m[1].trim());
  return out.filter((t) => t !== '');
}

/** The pieces of a secret to look for: the whole, each line, each `|` field of eight or more. */
function pieces(value: string): string[] {
  const out = [value];
  for (const line of value.split('\n'))
    for (const part of line.split('|')) if (part.length >= 8 && !part.startsWith('#') && !part.startsWith('-----')) out.push(part);
  return out;
}

const SECRET_TAGS = ['password', 'apikeys', 'key', 'secret', 'otp_seed', 'ldap_bindpw', 'radius_secret', 'prv', 'privkey', 'psk', 'pre-shared-key', 'Key', 'privateKey', 'community', 'enckey', 'tls', 'shared_key', 'auth_pass', 'proxy_passwd', 'auth-gen-token-secret'];

function bytesInclude(hay: Uint8Array, needle: string): boolean {
  const n = new TextEncoder().encode(needle);
  outer: for (let i = 0; i + n.length <= hay.length; i++) {
    for (let j = 0; j < n.length; j++) if (hay[i + j] !== n[j]) continue outer;
    return true;
  }
  return false;
}

let mirror: Mirror;
beforeAll(async () => {
  mirror = new Mirror(await Engine.init(fileLoader(WASM_PATH), treeDictionaries()));
});

describe('an OPNsense config.xml, read for the card', () => {
  it('lists interfaces with their addresses, static routes and the rule counts', () => {
    const p = previewPaste(mirror, emptyDocument(), XML, { x: 0, y: 0 });
    expect(p.platform).toBe('opnsense');
    expect(p.hostname).toBe('granite');
    const byName = new Map(p.interfaces.map((i) => [i.name, i.addresses]));
    expect(byName.get('igb1')).toEqual(['192.168.1.1/24']);
    expect(byName.get('vlan0.10')).toEqual(expect.arrayContaining(['10.10.10.1/24', '2001:db8:10::1/64']));
    expect(byName.get('igb2')).toEqual(['198.51.100.2/29']);
    // The WAN takes its address by DHCP: a method, not an address.
    expect(byName.get('igb0')).toEqual([]);
    expect(p.reading.routes).toEqual(
      expect.arrayContaining([
        { destination: '172.16.0.0/16', via: 'via 10.10.10.254' },
        { destination: '10.99.0.0/24', via: 'via 198.51.100.1' },
        { destination: '2001:db8:77::/48', via: 'via 2001:db8:10::fe' },
      ]),
    );
    // A route through a gateway with no address, and one switched off, are not listed.
    expect(p.reading.routes.length).toBe(3);
    expect(p.reading.counts).toEqual([
      { label: 'firewall rules', count: 6 },
      { label: 'NAT rules', count: 9 },
    ]);
  });

  it('keeps every credential out of the preview, the design and its saved bytes, and counts what the gate destroyed', () => {
    const p = previewPaste(mirror, emptyDocument(), XML, { x: 0, y: 0 });
    const saved = writePlain(p.addDoc);
    const dump = JSON.stringify(p);
    let checked = 0;
    for (const tag of SECRET_TAGS)
      for (const value of texts(tag))
        for (const piece of pieces(value)) {
          expect(dump, `<${tag}> reached the preview`).not.toContain(piece);
          expect(bytesInclude(saved, piece), `<${tag}> reached the saved design`).toBe(false);
          checked += 1;
        }
    expect(checked).toBeGreaterThan(25);
    const labels = p.destroyed.map((d) => d.label);
    expect(labels).toEqual(expect.arrayContaining(['password', 'psk', 'cert-key', 'snmp-community']));
  });

  it('shows no rule, NAT or route text in the preview beyond the routes listed', () => {
    const p = previewPaste(mirror, emptyDocument(), XML, { x: 0, y: 0 });
    const dump = JSON.stringify({ reading: p.reading, interfaces: p.interfaces });
    for (const words of ['Legacy: LAN to anywhere', 'IoT cannot reach the LAN', 'WireGuard in', '203.0.113.5', '192.168.1.10']) expect(dump).not.toContain(words);
  });

  it('draws the routes and the rule counts on the card, and neither row on a paste that has none', () => {
    const p = previewPaste(mirror, emptyDocument(), XML, { x: 0, y: 0 });
    const noop = () => undefined;
    const html = renderToStaticMarkup(createElement(PasteCard, { state: { kind: 'card', preview: p, base: null }, onText: noop, onPlatform: noop, onChoose: noop, onCancel: noop }));
    expect(html).toContain('Static routes');
    expect(html).toContain('172.16.0.0/16');
    expect(html).toContain('via 10.10.10.254');
    expect(html).toContain('6 firewall rules, 9 NAT rules');
    expect(html).toContain('192.168.1.1/24');
    const bare = { ...p, reading: { routes: [], counts: [] } };
    const none = renderToStaticMarkup(createElement(PasteCard, { state: { kind: 'card', preview: bare, base: null }, onText: noop, onPlatform: noop, onChoose: noop, onCancel: noop }));
    expect(none).not.toContain('Static routes');
    expect(none).not.toContain('NAT rules');
  });

  it('says "other values not read" for what no entry describes, and never calls it a secret', () => {
    const p = previewPaste(mirror, emptyDocument(), XML, { x: 0, y: 0 });
    expect(p.destroyed.map((d) => d.label)).not.toContain('unrecognised secret');
    const noop = () => undefined;
    const draw = (destroyed: { label: string; count: number }[]) =>
      renderToStaticMarkup(createElement(PasteCard, { state: { kind: 'card', preview: { ...p, destroyed }, base: null }, onText: noop, onPlatform: noop, onChoose: noop, onCancel: noop }));
    const html = draw([{ label: 'psk', count: 3 }, { label: OTHER_VALUES_LABEL, count: 191 }]);
    expect(html).toContain('psk ×3, 191 other values not read.');
    expect(html).not.toContain('unrecognised secret');
    expect(destroyedText({ label: OTHER_VALUES_LABEL, count: 1 })).toBe('1 other value not read');
    expect(destroyedText({ label: 'password', count: 2 })).toBe('password ×2');
  });
});
