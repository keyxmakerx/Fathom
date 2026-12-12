import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { createSketchDevice } from '../../document/commands';
import { addContainer, containersOnDevice } from '../../document/docker';
import { addDnsServer, addForward, dnsOfDevice, dnsServerChoices, dnsServersOf, dnsZoneChoices, serveZone } from '../../document/dns';
import { setDeviceField } from '../../document/edit';
import { emptyDocument, parseNodeId, type Document } from '../../document/model';
import { containerViews } from '../paste/dockerPaste';
import { ContainersSection } from './ContainersSection';
import type { EditorActions } from './contract';
import { DnsServerBlock, DnsSection, answersWords, outsideWords, serverTitle } from './DnsSection';
import { ForwardForm, ForwardersForm, ServerForm, ZoneForm } from './DnsForms';
import { DEFAULT_SECTIONS, DEVICE_SECTIONS } from './panelSections';

const NOW = 1_700_000_000_000;
let tick = 0;
const at = () => ({ actor: '01HF7YAT000000000000000007', now: NOW + ++tick });

const FOOTNOTE = 'Fathom records what the config says. It never asks a DNS server anything.';

interface Fixture {
  doc: Document;
  fw: string;
  pi: string;
  unbound: string;
  pihole: string;
}

/** A firewall "painite" running Unbound, and a Pi-hole in a container on "dockerhost"; Unbound forwards to it. */
function fixture(): Fixture {
  let doc = createSketchDevice(emptyDocument(), at());
  doc = createSketchDevice(doc, at());
  const [fw, pi] = doc.nodes.filter((n) => parseNodeId(n.id).kind === 'Device').map((n) => n.id);
  doc = setDeviceField(doc, fw, 'hostname', 'painite', at());
  doc = setDeviceField(doc, pi, 'hostname', 'dockerhost', at());
  doc = addContainer(doc, { hostDeviceId: pi, name: 'ruby' }, at());
  const ruby = containersOnDevice(doc, pi).find((c) => c.name === 'ruby')!.id;
  doc = addDnsServer(doc, { ownerId: fw, software: 'unbound', role: 'resolver' }, at());
  doc = addDnsServer(doc, { ownerId: ruby, software: 'pihole', role: 'resolver' }, at());
  const unbound = dnsServersOf(doc, fw)[0].id;
  const pihole = dnsServersOf(doc, ruby)[0].id;
  doc = addForward(doc, { serverId: unbound, targetId: pihole }, at());
  return { doc, fw, pi, unbound, pihole };
}

function actionsFor(doc: Document, canWrite: boolean, sent: unknown[] = []): EditorActions {
  return {
    containersOf: (id) => containerViews(doc, id),
    dns: {
      dnsOf: (id) => dnsOfDevice(doc, id),
      servers: () => dnsServerChoices(doc),
      zones: () => dnsZoneChoices(doc),
      onDns: canWrite
        ? async (change) => {
            sent.push(change);
          }
        : undefined,
    },
  };
}

const fold = (doc: Document, id: string, canWrite: boolean) => renderToStaticMarkup(createElement(DnsSection, { deviceId: id, actions: actionsFor(doc, canWrite) }));
const containers = (doc: Document, host: string, canWrite: boolean) =>
  renderToStaticMarkup(createElement(ContainersSection, { deviceId: host, actions: actionsFor(doc, canWrite) }));
const count = (html: string, what: string) => html.split(what).length - 1;

describe('the DNS fold on a device (MOD-12)', () => {
  it("shows the approved sketch: 'DNS · Unbound · resolver' and 'Forwards to ruby on dockerhost (Pi-hole) for everything'", () => {
    const { doc, fw } = fixture();
    const html = fold(doc, fw, true);
    expect(html).toContain('DNS · Unbound · resolver');
    expect(html).toContain('<strong>ruby</strong> on dockerhost (Pi-hole)');
    expect(html).toContain('for everything');
    expect(html).toContain(FOOTNOTE);
  });

  it('says a one-domain forward with the domain in code, and outside forwarders as outside the design', () => {
    const f = fixture();
    let doc = addForward(f.doc, { serverId: f.unbound, targetId: f.pihole, domain: 'lab.internal' }, at());
    doc = addDnsServer(doc, { ownerId: f.pi, software: 'coredns', role: 'resolver', forwarders: ['1.1.1.1', '9.9.9.9'] }, at());
    const html = fold(doc, f.fw, true);
    expect(html).toContain('<code>lab.internal</code>');
    const own = renderToStaticMarkup(createElement(DnsSection, { deviceId: f.pi, actions: actionsFor(doc, false) }));
    expect(own).toContain('Forwards to 1.1.1.1, 9.9.9.9');
    expect(own).toContain('outside the design');
    expect(outsideWords(['1.1.1.1', '9.9.9.9'])).toBe('Forwards to 1.1.1.1, 9.9.9.9');
  });

  it('lists a zone the server serves', () => {
    const f = fixture();
    const doc = serveZone(f.doc, { serverId: f.unbound, zone: { name: 'home.arpa' } }, at());
    expect(fold(doc, f.fw, false)).toContain('<code>home.arpa</code>');
  });

  it('gives the editor the controls and a reader none', () => {
    const { doc, fw } = fixture();
    const editor = fold(doc, fw, true);
    for (const id of ['dns-edit', 'dns-forward', 'dns-outside-edit', 'dns-zone', 'dns-add']) expect(editor).toContain(`data-testid="${id}"`);
    const reader = fold(doc, fw, false);
    expect(reader).toContain('DNS · Unbound');
    for (const word of ['<button', '<form', '<input', '<select']) expect(reader).not.toContain(word);
  });

  it('draws nothing for a device with no server and a reader; a quiet button for an editor', () => {
    const { doc, pi } = fixture();
    expect(fold(doc, pi, false)).toBe('');
    const html = fold(doc, pi, true);
    expect(html).toContain('Add a DNS server for this device');
    expect(html).not.toContain('<details');
  });

  it('draws nothing when the actions do not carry DNS', () => {
    const { doc, fw } = fixture();
    expect(renderToStaticMarkup(createElement(DnsSection, { deviceId: fw, actions: { containersOf: (id) => containerViews(doc, id) } }))).toBe('');
  });
});

describe("the target's quiet line", () => {
  it('says who forwards to it, with the domain when there is one', () => {
    const f = fixture();
    const doc = addForward(f.doc, { serverId: f.unbound, targetId: f.pihole, domain: 'lab.internal' }, at());
    const html = containers(doc, f.pi, false);
    expect(html).toContain('ruby answers forwards from painite</p>');
    expect(html).toContain('ruby answers forwards from painite for lab.internal');
    const view = dnsServersOf(doc, dnsOfDevice(doc, f.pi)!.containers[0].id)[0];
    expect(answersWords(view.ownerName, view.answers[0])).toBe('ruby answers forwards from painite');
  });
});

describe('a container’s DNS server in the Containers section', () => {
  it('sits under its container, with the footnote, and a reader gets no controls', () => {
    const { doc, pi } = fixture();
    const html = containers(doc, pi, false);
    expect(html).toContain('DNS · Pi-hole · resolver');
    expect(html).toContain(FOOTNOTE);
    expect(html).not.toContain('<button');
  });

  it('gives an editor an add button under each container', () => {
    const { doc, pi } = fixture();
    expect(count(containers(doc, pi, true), 'data-testid="dns-add"')).toBe(1);
  });

  it('draws no DNS under a container with none for a reader', () => {
    const f = fixture();
    const doc = addContainer(f.doc, { hostDeviceId: f.pi, name: 'caddy' }, at());
    expect(count(containers(doc, f.pi, false), 'data-testid="dns-server"')).toBe(1);
  });
});

describe('the forms', () => {
  const f = fixture();
  const views = dnsOfDevice(f.doc, f.fw)!.own;
  const noop = () => undefined;
  const props = { busy: false, onSubmit: noop, onCancel: noop };
  const html = (el: ReturnType<typeof createElement>) => renderToStaticMarkup(el);

  it('the add form offers the software and the role, with the words', () => {
    const out = html(createElement(ServerForm, { ...props, ownerId: f.fw, initial: null, submit: 'Add DNS server' }));
    expect(out).toContain('Pi-hole');
    expect(out).toContain('resolver and authoritative');
    expect(out).toContain('Add DNS server');
  });

  it('the forward form lists every server, the asking one too (the Rust guard answers for it)', () => {
    const out = html(createElement(ForwardForm, { ...props, server: views[0], targets: dnsServerChoices(f.doc) }));
    expect(count(out, '<option')).toBe(2 + 2);
    expect(out).toContain('selected=""');
  });

  it('the forwarders form starts from what the server holds', () => {
    const doc = addDnsServer(f.doc, { ownerId: f.pi, software: 'bind', role: 'authoritative', forwarders: ['1.1.1.1', '9.9.9.9'] }, at());
    const server = dnsServersOf(doc, f.pi)[0];
    expect(html(createElement(ForwardersForm, { ...props, server }))).toContain('value="1.1.1.1, 9.9.9.9"');
  });

  it('the zone form offers the zones the server does not serve yet, and a new one', () => {
    const doc = serveZone(f.doc, { serverId: f.pihole, zone: { name: 'lab.internal' } }, at());
    const server = dnsServersOf(doc, dnsOfDevice(doc, f.fw)!.deviceId)[0];
    const out = html(createElement(ZoneForm, { ...props, server, zones: dnsZoneChoices(doc) }));
    expect(out).toContain('lab.internal');
    expect(out).toContain('A new zone');
  });
});

describe('words and the panel list', () => {
  it('titles a server by software and role', () => {
    expect(serverTitle({ softwareWords: 'Unbound', role: 'resolver' })).toBe('DNS · Unbound · resolver');
    expect(serverTitle({ softwareWords: 'BIND', role: 'both' })).toBe('DNS · BIND · resolver and authoritative');
  });

  it('DNS is a panel section, after the hostnames', () => {
    const ids = DEVICE_SECTIONS.map((s) => s.id) as string[];
    expect(ids.indexOf('dns')).toBe(ids.indexOf('hostnames') + 1);
    expect(DEFAULT_SECTIONS.order).toContain('dns');
  });

  it('a block with no lines is just its title', () => {
    const f = fixture();
    const doc = addDnsServer(f.doc, { ownerId: f.pi, software: 'technitium', role: 'both' }, at());
    const server = dnsServersOf(doc, f.pi)[0];
    const out = renderToStaticMarkup(createElement(DnsServerBlock, { server, actions: actionsFor(doc, false) }));
    expect(out).toContain('DNS · Technitium · resolver and authoritative');
    expect(out).not.toContain('dns-lines');
  });
});
