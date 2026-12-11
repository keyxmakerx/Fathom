import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { Found } from '../../api/discovery';
import { createSketchDevice } from '../../document/commands';
import { emptyDocument } from '../../document/model';
import { FoundPanel, waitingCount } from './FoundPanel';

const NOW = 1_800_000_000_000;
const doc = createSketchDevice(emptyDocument(), { now: 1, actor: 't', hostname: 'core-sw1' });

const value: Found = {
  readings: [],
  hosts: { source: 'S', readAt: NOW - 5 * 60_000, hosts: [{ hostid: '1', host: 'web-01', interfaces: [{ ip: '10.20.20.41', main: 1 }], groups: ['Servers'] }] },
  agents: [{ address: '10.20.40.2', engineId: 'ab', state: 'seen', seenAt: 1 }],
  sources: [{ id: 'S', name: 'Zabbix', system: 'zabbix' }],
  choices: { source: 'S', groups: [], decisions: { 'ip:10.20.40.2': 'hidden' } },
};

const render = (canDraw: boolean) =>
  renderToStaticMarkup(
    createElement(FoundPanel, { organisation: 'O', designId: 'D', doc, load: { status: 'ready', value }, reload: () => {}, canDraw, onApply: () => {}, now: NOW }),
  );

describe('the Found panel', () => {
  it('lists the open finds with their places, offers Add, and folds the hidden ones', () => {
    const html = render(true);
    expect(html).toContain('web-01');
    expect(html).toContain('10.20.20.41');
    expect(html).toContain('Zabbix');
    expect(html).toContain('Add 1 device');
    expect(html).toContain('Hidden 1');
    expect(html).toContain('Read 5 min ago, 1 host.');
    expect(html).not.toContain('10.20.40.2');
    expect(waitingCount(doc, { status: 'ready', value })).toBe(1);
  });

  it('lets someone who only reads see the list, and change nothing', () => {
    const html = render(false);
    expect(html).toContain('web-01');
    expect(html).not.toContain('Add 1 device');
    expect(html).not.toContain('type="checkbox"');
    expect(html).not.toContain('Read now');
  });
});
