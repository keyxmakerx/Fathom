import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { createSketchDevice } from '../../document/commands';
import { addContainer, addPublishedPort, containersOnDevice } from '../../document/docker';
import { setDeviceField } from '../../document/edit';
import { addHostname, hostnames, hostnamesOfDevice, proxyChoices, type HostnameView } from '../../document/hostnames';
import { edgesOut, emptyDocument, parseNodeId, type Document } from '../../document/model';
import { containerViews } from '../paste/dockerPaste';
import { ContainersSection } from './ContainersSection';
import type { EditorActions } from './contract';
import { HostnameForm, HostnamesSection, changeFromDraft, draftOf, hostnameMeta, routesWords } from './HostnamesSection';

const NOW = 1_700_000_000_000;
let tick = 0;
const at = () => ({ actor: '01HF7YAT000000000000000007', now: NOW + ++tick });

const FOOTNOTE = 'Fathom stores the name only and never looks it up.';

interface Fixture {
  doc: Document;
  host: string;
  fw: string;
  immich: string;
  caddy: string;
  port: string;
}

/** A host with `immich` (publishing 2283) and `caddy`, a firewall, and the names the owner's sketch shows. */
function fixture(): Fixture {
  let doc = createSketchDevice(emptyDocument(), at());
  doc = createSketchDevice(doc, at());
  const [host, fw] = doc.nodes.filter((n) => parseNodeId(n.id).kind === 'Device').map((n) => n.id);
  doc = setDeviceField(doc, host, 'hostname', 'dockerhost', at());
  doc = setDeviceField(doc, fw, 'hostname', 'fw1', at());
  doc = addContainer(doc, { hostDeviceId: host, name: 'immich' }, at());
  doc = addContainer(doc, { hostDeviceId: host, name: 'caddy' }, at());
  const [immich, caddy] = ['immich', 'caddy'].map((n) => containersOnDevice(doc, host).find((c) => c.name === n)!.id);
  doc = addPublishedPort(doc, { containerId: immich, protocol: 'tcp', containerPort: 2283, hostPort: 2283 }, at());
  const port = edgesOut(doc, immich, 'HasPublishedPort')[0].to;
  return { doc, host, fw, immich, caddy, port };
}

function actionsFor(doc: Document, canWrite: boolean): EditorActions {
  return {
    containersOf: (id) => containerViews(doc, id),
    hostnames: { hostnamesOf: (id) => hostnamesOfDevice(doc, id), proxies: () => proxyChoices(doc), onHostname: canWrite ? async () => undefined : undefined },
  };
}

const containers = (doc: Document, host: string, canWrite: boolean) => renderToStaticMarkup(createElement(ContainersSection, { deviceId: host, actions: actionsFor(doc, canWrite) }));
const fold = (doc: Document, id: string, canWrite: boolean) => renderToStaticMarkup(createElement(HostnamesSection, { deviceId: id, actions: actionsFor(doc, canWrite) }));
const count = (html: string, what: string) => html.split(what).length - 1;

function withNames(): Fixture {
  const f = fixture();
  let doc = addHostname(f.doc, { name: 'photos.example.net', public: true, servedBy: f.immich, routedVia: f.caddy, tls: 'terminates' }, at());
  doc = addHostname(doc, { name: 'raw.example.net', public: false, servedBy: f.port }, at());
  doc = addHostname(doc, { name: 'wiki.example.net', public: true, servedBy: f.fw, routedVia: f.caddy, tls: 'passes_through' }, at());
  return { ...f, doc };
}

describe('hostnames under each container (MOD-11)', () => {
  it("shows the approved sketch: the name, public, 'via caddy, TLS ends there' under immich, and 'Routes 2 hostnames' under caddy", () => {
    const { doc, host } = withNames();
    const html = containers(doc, host, true);
    expect(html).toContain('photos.example.net');
    expect(html).toContain('public · via caddy, TLS ends there');
    expect(html).toContain('Routes 2 hostnames');
    // A name answered by one of the container's ports says which port; inside-only is said in words.
    expect(html).toContain('raw.example.net');
    expect(html).toContain('answered on port 2283→2283/tcp · inside only');
    // wiki is answered by the firewall: it is only counted under caddy, and listed on the firewall's own fold.
    expect(html).not.toContain('wiki.example.net');
  });

  it('says the footnote once, however many names there are', () => {
    const { doc, host } = withNames();
    expect(count(containers(doc, host, true), FOOTNOTE)).toBe(1);
    expect(count(containers(doc, host, false), FOOTNOTE)).toBe(1);
  });

  it('lets an editor add under every container and edit or remove a name', () => {
    const { doc, host } = withNames();
    const html = containers(doc, host, true);
    expect(count(html, 'Add a hostname')).toBe(2);
    expect(html).toContain('aria-label="Edit photos.example.net"');
  });

  it('shows a reader the same lists with no controls', () => {
    const { doc, host } = withNames();
    const html = containers(doc, host, false);
    expect(html).toContain('photos.example.net');
    expect(html).toContain('Routes 2 hostnames');
    expect(html).not.toContain('Add a hostname');
    expect(html).not.toContain('>Edit<');
    expect(html).not.toContain('<form');
    expect(html).not.toContain('<select');
  });

  it('shows a reader of a host with no names nothing about hostnames, and no footnote', () => {
    const { doc, host } = fixture();
    const html = containers(doc, host, false);
    expect(html).toContain('immich');
    expect(html).not.toContain('hostname');
    expect(html).not.toContain(FOOTNOTE);
  });

  it('counts one name as "1 hostname"', () => {
    expect(routesWords(1)).toBe('Routes 1 hostname');
    expect(routesWords(12)).toBe('Routes 12 hostnames');
  });

  it('lists a name nothing answers under the proxy that routes it', () => {
    const f = fixture();
    const doc = addHostname(f.doc, { name: 'lonely.example.net', routedVia: f.caddy }, at());
    const html = containers(doc, f.host, false);
    expect(html).toContain('lonely.example.net');
    expect(html).toContain('routed here');
    expect(html).toContain('Routes 1 hostname');
  });
});

describe("a device's Hostnames fold", () => {
  it('lists what the device answers or routes, open, with where the rest is answered', () => {
    const { doc, fw } = withNames();
    const own = addHostname(doc, { name: 'fw.example.net', public: false, servedBy: fw }, at());
    const html = fold(own, fw, true);
    expect(html).toContain('Hostnames');
    expect(html).toContain('fw.example.net');
    expect(html).toContain('wiki.example.net');
    expect(html).toContain('2 names');
    expect(html).toMatch(/<details[^>]* open=""/);
    expect(count(html, FOOTNOTE)).toBe(1);
  });

  it('leaves the footnote to the Containers section on a host that has one, so a panel says it once', () => {
    const { doc, host } = fixture();
    const own = addHostname(doc, { name: 'dockerhost.home.arpa', servedBy: host }, at());
    expect(count(fold(own, host, true), FOOTNOTE)).toBe(0);
    expect(count(containers(own, host, true) + fold(own, host, true), FOOTNOTE)).toBe(1);
  });

  it('is not there for a device with none, but an editor is offered a way to add one', () => {
    const { doc, host } = fixture();
    expect(fold(doc, host, false)).toBe('');
    const html = fold(doc, host, true);
    expect(html).toContain('Add a hostname');
    expect(html).not.toContain('<details');
    expect(html).not.toContain(FOOTNOTE);
  });

  it("shows a reader a device's names with nothing to change", () => {
    const { doc, fw } = withNames();
    const html = fold(doc, fw, false);
    expect(html).toContain('wiki.example.net');
    expect(html).not.toContain('Add a hostname');
    expect(html).not.toContain('<form');
  });

  it('draws nothing for a device the design does not have', () => {
    expect(fold(fixture().doc, 'device:01HF7YAT00000000000000NONE', true)).toBe('');
  });
});

describe('the form', () => {
  const f = fixture();
  const render = (initial: HostnameView | null) =>
    renderToStaticMarkup(
      createElement(HostnameForm, {
        initial,
        serveOptions: [
          { value: f.immich, label: 'This container' },
          { value: f.port, label: 'Its port 2283→2283/tcp' },
        ],
        defaultServedBy: f.immich,
        proxies: proxyChoices(f.doc),
        submit: 'Add hostname',
        busy: false,
        onSubmit: () => undefined,
        onCancel: () => undefined,
      }),
    );

  it('asks for the name, public or inside, what answers it, the proxy and a note; TLS only once a proxy is picked', () => {
    const html = render(null);
    for (const word of ['Name', 'Reachable from', 'The internet (public)', 'Inside only', 'Answered by', 'This container', 'Its port 2283→2283/tcp', 'Routed through (a proxy)', 'No proxy', 'caddy on dockerhost', 'fw1', 'Note', 'Add hostname']) {
      expect(html).toContain(word);
    }
    expect(html).not.toContain('At the proxy');
    expect(html).toContain('disabled=""'); // no name yet: nothing to add
  });

  it('shows the TLS choice for a name that has a proxy', () => {
    const doc = addHostname(f.doc, { name: 'photos.example.net', servedBy: f.immich, routedVia: f.caddy, tls: 'terminates' }, at());
    const html = render(hostnames(doc)[0]);
    expect(html).toContain('At the proxy');
    expect(html).toContain('TLS ends at the proxy');
    expect(html).toContain('TLS passes through to the service');
  });
});

describe('what a save sends', () => {
  const f = fixture();
  const doc = addHostname(f.doc, { name: 'photos.example.net', public: true, servedBy: f.immich, routedVia: f.caddy, tls: 'terminates' }, at());
  const view = hostnames(doc)[0];

  it('a new name sends what it has, with the container answering it', () => {
    const d = { ...draftOf(null, f.immich), name: 'photos.example.net', visibility: 'public', routedVia: f.caddy, tls: 'terminates' };
    expect(changeFromDraft(d, null, null)).toEqual({ kind: 'add', fields: { name: 'photos.example.net', public: true, servedBy: f.immich, routedVia: f.caddy, tls: 'terminates' } });
    expect(changeFromDraft({ ...draftOf(null, f.immich), name: 'a.example.net' }, null, null)).toEqual({ kind: 'add', fields: { name: 'a.example.net', servedBy: f.immich } });
  });

  it('an edit sends only what changed, so an old name is not written again', () => {
    const from = draftOf(view, f.immich);
    expect(changeFromDraft({ ...from, visibility: 'inside' }, from, view.id)).toEqual({ kind: 'update', id: view.id, patch: { public: false }, links: {} });
    expect(changeFromDraft({ ...from, tls: 'passes_through' }, from, view.id)).toEqual({ kind: 'update', id: view.id, patch: {}, links: { tls: 'passes_through' } });
    expect(changeFromDraft({ ...from, routedVia: '' }, from, view.id)).toEqual({ kind: 'update', id: view.id, patch: {}, links: { routedVia: null, tls: null } });
    expect(changeFromDraft(from, from, view.id)).toEqual({ kind: 'update', id: view.id, patch: {}, links: {} });
  });
});

describe('the row words', () => {
  it('say public or inside only, and the proxy with what it does to TLS; nothing for what the design does not say', () => {
    const base: HostnameView = { id: 'h', name: 'a.example.net', public: null, note: '', servedBy: null, routedVia: null, tls: null };
    expect(hostnameMeta(base, 'x')).toBe('');
    expect(hostnameMeta({ ...base, public: false }, 'x')).toBe('inside only');
    const via = { id: 'c', kind: 'Container' as const, label: 'caddy' };
    expect(hostnameMeta({ ...base, public: true, routedVia: via, tls: 'passes_through' }, 'x')).toBe('public · via caddy, TLS passes through');
    expect(hostnameMeta({ ...base, routedVia: via }, 'x')).toBe('via caddy');
  });
});
