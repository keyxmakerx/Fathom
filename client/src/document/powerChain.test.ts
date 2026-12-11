import { describe, expect, it } from 'vitest';

import { connectPorts } from './cables';
import { chainWords, feedWords, powerFeed, powerFeeds, powerLensKeys } from './powerChain';
import { at, device, rack } from './powerFixture';

describe('power, followed along power cables', () => {
  it('says what a device is powered by, from the UPS down, and that it is single-fed', () => {
    const { doc, sw, ups } = rack();
    const feed = powerFeed(doc, sw.id);
    expect(feed.state).toBe('single-fed');
    expect(feed.upses).toEqual([ups.id]);
    expect(feed.inlets.map((i) => i.label)).toEqual(['PSU1', 'PSU2']);
    expect(chainWords(feed.inlets[0]!.chain)).toBe('UPS-1 → PDU-A outlet 3');
    expect(chainWords(feed.inlets[1]!.chain)).toBe('not cabled to power');
    expect(feedWords(feed, () => 'UPS-1')).toBe('On UPS-1 · single-fed');
  });

  it('lists what a UPS feeds, through the PDU below it', () => {
    const { doc, ups } = rack();
    const fed = powerFeeds(doc, ups.id);
    expect(fed.devices.map((d) => [d.name, d.outlet, d.via.join('/')])).toEqual([
      ['core-sw1', '3', 'PDU-A'],
      ['nas-1', '2', ''],
      ['PDU-A', '1', ''],
    ]);
    expect(fed.cables).toHaveLength(3);
  });

  it('says a device with no inlets, or none cabled, is on no UPS', () => {
    let { doc } = rack();
    const lamp = device(doc, 'lamp', null, [['IN', 'c14']]);
    doc = lamp.doc;
    expect(feedWords(powerFeed(doc, lamp.id), (id) => id)).toBe('Not cabled to power');
    const bare = device(doc, 'bare', null, []);
    expect(feedWords(powerFeed(bare.doc, bare.id), (id) => id)).toBe('No power inlets drawn');
  });

  it('keeps lit under the Power lens what a UPS feeds, or what feeds a device', () => {
    const { doc, ups, pdu, sw, nas } = rack();
    const fromUps = powerLensKeys(doc, ups.id);
    for (const id of [ups.id, pdu.id, sw.id, nas.id]) expect(fromUps.has(id)).toBe(true);
    const fromSwitch = powerLensKeys(doc, sw.id);
    expect(fromSwitch.has(pdu.id) && fromSwitch.has(ups.id)).toBe(true);
    expect(fromSwitch.has(nas.id)).toBe(false);
  });

  it('never walks round a loop', () => {
    let { doc, pdu, sw } = rack();
    const strip = device(doc, 'strip', 'pdu', [['IN', 'c14'], ['1', 'c13']]);
    doc = strip.doc;
    // A strip fed from PDU-A outlet 4 that feeds PDU-A back: wrong on the floor, and it must still end.
    doc = connectPorts(doc, pdu.ports['4']!, strip.ports['IN']!, {}, at());
    expect(powerFeeds(doc, pdu.id).devices.map((d) => d.name)).toEqual(['core-sw1', 'strip']);
    expect(powerFeed(doc, sw.id).state).toBe('single-fed');
  });
});
