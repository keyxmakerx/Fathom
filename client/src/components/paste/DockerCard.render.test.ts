// MOD-8: the card's words, drawn without a browser. The wasm is not needed: a read is just data.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { createSketchDevice } from '../../document/commands';
import { setDeviceField } from '../../document/edit';
import { emptyDocument, parseNodeId, type Document } from '../../document/model';
import type { DockerRead } from '../../engine/engine';
import { ContainersSection } from '../drawing/ContainersSection';
import { applyDocker } from './dockerPaste';
import { DockerCard } from './DockerCard';

const NOW = 1_700_000_000_000;

const READ: DockerRead = {
  source: 'ps',
  containers: [
    { name: 'jellyfin', networks: ['media'], ports: [{ protocol: 'tcp', containerPort: 8096, hostPort: 8096, hostAddress: null }] },
    { name: 'web', networks: ['bridge'], ports: [{ protocol: 'tcp', containerPort: 80, hostPort: 8080, hostAddress: '127.0.0.1' }] },
  ],
  networks: [
    { name: 'media', driver: 'bridge', driverAssumed: true, subnets: [], gateways: [] },
    { name: 'bridge', driver: 'bridge', driverAssumed: false, subnets: [], gateways: [] },
  ],
  destroyed: { environment: 12, labels: 3, command: 2, other: 0, credentialNames: 0 },
  skipped: [{ what: 'container web: port ${P}:80', why: 'it is written with ${…} interpolation, which is not expanded' }],
  notes: [],
  exposedOnly: 1,
};

function hostDoc(): { doc: Document; chassisId: string; deviceId: string } {
  let doc = createSketchDevice(emptyDocument(), { now: NOW });
  const deviceId = doc.nodes.find((n) => parseNodeId(n.id).kind === 'Device')!.id;
  const chassisId = doc.nodes.find((n) => parseNodeId(n.id).kind === 'Chassis')!.id;
  doc = setDeviceField(doc, deviceId, 'hostname', 'blackopal', { now: NOW });
  doc = setDeviceField(doc, deviceId, 'role', 'server', { now: NOW });
  return { doc, chassisId, deviceId };
}

const card = (doc: Document, selected: string | null) =>
  renderToStaticMarkup(createElement(DockerCard, { read: READ, doc, selectedChassisId: selected, onApply: () => {}, onCancel: () => {} }));

describe('DockerCard', () => {
  it('starts on the selected server, with a tick per container, the removed-values line and an Add button', () => {
    const { doc, chassisId } = hostDoc();
    const html = card(doc, chassisId);
    expect(html).toContain('<option value="device:');
    expect(html).toMatch(/selected/);
    expect(html).toContain('jellyfin');
    expect(html).toContain('8096→8096/tcp');
    expect(html).toContain('127.0.0.1:8080→80/tcp');
    expect(html).toContain('12 environment values removed in your browser before anything was sent.');
    expect(html).toContain('Left out (1)');
    expect(html).toMatch(/Add 2 containers/);
    expect((html.match(/type="checkbox"/g) ?? []).length).toBe(2);
    expect(html).not.toContain('Not in this paste');
  });

  it('asks which server when none is selected, and offers no preview until one is chosen', () => {
    const { doc } = hostDoc();
    const html = card(doc, null);
    expect(html).toContain('Choose a device');
    expect(html).not.toContain('docker-rows');
    expect(html).toMatch(/disabled=""[^>]*>Add 2 containers/);
  });

  it('shows what the host already has under "Not in this paste", unticked', () => {
    const { doc, deviceId, chassisId } = hostDoc();
    const first = applyDocker(
      doc,
      deviceId,
      { ...READ, containers: [{ name: 'old-thing', networks: [], ports: [] }] },
      new Set(['old-thing']),
      new Set(),
      { now: NOW },
    ).doc;
    const html = card(first, chassisId);
    expect(html).toContain('Not in this paste');
    expect(html).toContain('old-thing');
    // The two pasted rows are ticked; the one under "Not in this paste" is not.
    expect((html.match(/checked=""/g) ?? []).length).toBe(2);
  });
});

describe('ContainersSection', () => {
  it('lists a host\'s containers read-only, and nothing for a host with none', () => {
    const rows = [{ id: 'container:1', name: 'jellyfin', networks: ['media'], ports: ['8096→8096/tcp'] }];
    const html = renderToStaticMarkup(createElement(ContainersSection, { deviceId: 'd', actions: { containersOf: () => rows } }));
    expect(html).toContain('1 container');
    expect(html).toContain('jellyfin');
    expect(html).toContain('8096→8096/tcp');
    expect(html).not.toContain('<input');
    expect(renderToStaticMarkup(createElement(ContainersSection, { deviceId: 'd', actions: { containersOf: () => [] } }))).toBe('');
  });
});
