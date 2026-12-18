import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { startDevicePage } from '../../document/devicePage';
import { factBlock, type LoginsOf } from '../../document/docFacts';
import { docVersions } from '../../document/docHistory';
import { linkTargets, mentionsOf, refLabel, type FactSet } from '../../document/docRefs';
import { addDoc, devicePageOf, docView, docsOf, editDoc, thingLabel } from '../../document/docs';
import { at, house } from '../../document/docFixture';
import type { Document } from '../../document/model';
import { DocsContext, type DocsApi } from './context';
import { DocHistory } from './DocHistory';
import { DocsOverlay } from './DocsOverlay';
import { DocsSection } from './DocsSection';

function apiOver(doc: Document, canEdit = true): DocsApi {
  return {
    canEdit,
    of: (id: string) => docsOf(doc, id),
    get: (id: string) => docView(doc, id),
    all: () => [],
    label: (id: string) => thingLabel(doc, id),
    refLabel: (id: string) => refLabel(doc, id),
    facts: (id: string, set: FactSet, logins: LoginsOf) => factBlock(doc, id, set, logins),
    mentions: (id: string) => mentionsOf(doc, id),
    targets: (q: string) => linkTargets(doc, q),
    devicePage: (id: string) => devicePageOf(doc, id),
    versions: (id: string) => docVersions(doc, id),
    show: () => true,
  } as unknown as DocsApi;
}

const section = (api: DocsApi, ownerId: string) =>
  renderToStaticMarkup(createElement(DocsContext.Provider, { value: api }, createElement(DocsSection, { ownerId })));

describe("a device's Docs tab (#59)", () => {
  it("offers Start this device's page to an editor when the device has none", () => {
    const h = house();
    const html = section(apiOver(h.doc), h.sw.id);
    expect(html).toContain("Start this device&#x27;s page");
    expect(html).toContain('Fathom writes the first draft from the design');
    expect(html).not.toContain('engine');
    expect(section(apiOver(h.doc, false), h.sw.id)).toContain('No device page yet.');
  });

  it('draws the page with its facts read now, marked as from the design, and lists who mentions it', () => {
    const h = house();
    const made = startDevicePage(h.doc, h.sw.id, at());
    const runbook = addDoc(made.doc, { kind: 'design' }, { title: 'Core switch swap', body: `Move [[${h.sw.id}]] Et49.`, how: 'typed', kind: 'runbook' }, at());
    const html = section(apiOver(runbook.doc), h.sw.id);
    expect(html).toContain('sw-core · device page');
    expect(html).toContain('From the design · stays current');
    expect(html).toContain('House › R1 · U5');
    expect(html).toContain('10.0.10.2');
    expect(html).toContain('Et49 → fw-01 igc1');
    expect(html).toContain('<h3>What it does</h3>');
    expect(html).toContain('Mentioned in');
    expect(html).toContain('Runbook · Core switch swap');
    // The vault is not open in this render: logins are said to be there, never shown.
    expect(html).toContain('Kept in the vault');
  });
});

describe('a doc page (#59)', () => {
  it('draws links as chips with the names things have now', () => {
    const h = house();
    const made = addDoc(h.doc, { kind: 'design' }, { title: 'Core switch swap', body: `Move the trunk on [[${h.sw.id}]] to [[${h.fw.id}]].`, how: 'typed', kind: 'runbook' }, at());
    const html = renderToStaticMarkup(
      createElement(DocsContext.Provider, { value: apiOver(made.doc) }, createElement(DocsOverlay, { view: { kind: 'doc', id: made.id }, onView: () => {}, onClose: () => {} })),
    );
    expect(html).toContain('>sw-core</button>');
    expect(html).toContain('>fw-01</button>');
    expect(html).toContain('Runbook · about the design');
    expect(html).toContain('Print');
    expect(html).not.toContain(`[[${h.sw.id}]]`);
  });

  it('compares two versions struck and bold, and offers Restore', () => {
    const made = addDoc(house().doc, { kind: 'design' }, { title: 'Swap', body: '1. Move the trunk.\n2. Reboot fw-01.', how: 'typed', kind: 'runbook' }, at());
    const next = editDoc(made.doc, made.id, { body: '1. Move the trunk.\n2. Check VLAN 10.' }, at());
    const html = renderToStaticMarkup(createElement(DocHistory, { api: apiOver(next), id: made.id, nameOf: () => 'Key Maker' }));
    expect(html).toContain('<del>2. Reboot fw-01.');
    expect(html).toContain('<ins>2. Check VLAN 10.');
    expect(html).toContain('Restore version 1');
    expect(html).toContain('Nothing is erased');
  });
});
