// #295: a device in a known rack at an unknown unit (schema 0.47, MountedIn.position_u 0..1).
import { describe, expect, it } from 'vitest';
import { HolderNotEmptyError, moveChassis, mountSpotUnknown, movePlacement, removeHolder } from './commands';
import { at, device, house } from './docFixture';
import { setRackHeight } from './edit';
import { edgesOut, type Document } from './model';
import { undo, undoable } from './undo';
import { rackDevices, rackSpot, viewOf } from './view';
import { addDevice, docWithRack } from '../import/testkit';

const ACTOR = '01ARZ3NDEKTSV4RRFFQ69G5FAV';

function withSpotUnknown(): { doc: Document; rackId: string; chassis: string; deviceId: string } {
  const h = house();
  const nas = device(h.doc, 'nas-01', [['eth0', 'rj45']]);
  const doc = mountSpotUnknown(nas.doc, nas.chassis, h.rackId, 2, at());
  return { doc, rackId: h.rackId, chassis: nas.chassis, deviceId: nas.id };
}

describe('a device in a known rack, spot unknown (#295)', () => {
  it('is in the rack with no unit, listed apart from the racked devices', () => {
    const { doc, rackId, chassis } = withSpotUnknown();
    const mounted = edgesOut(doc, chassis, 'MountedIn');
    expect(mounted.map((e) => e.to)).toEqual([rackId]);
    expect(mounted[0]!.fields['MountedIn.position_u']).toBeUndefined();
    const rack = viewOf(doc, []).racks.find((r) => r.id === rackId)!;
    expect(rack.chassis.some((c) => c.id === chassis)).toBe(false);
    expect(rack.spotUnknown?.map((c) => c.id)).toEqual([chassis]);
    expect(rackDevices(rack).map((c) => c.id)).toContain(chassis);
    const strip = rack.spotUnknown![0]!;
    expect(strip.placement).toMatchObject({ kind: 'rack', rackId, spotUnknown: true });
    expect(rackSpot(strip)).toBe('spot unknown');
    // It takes no unit: every unit but sw-core's U5 is still free.
    expect(rack.freeRuns).toEqual([
      { fromU: 1, toU: 4 },
      { fromU: 6, toU: 12 },
    ]);
  });

  it('is in nobody\'s way: a device can go to U1, and the rack can shrink past where it is not', () => {
    const { doc, rackId } = withSpotUnknown();
    const other = device(doc, 'ap-01', [['eth0', 'rj45']]);
    expect(() => movePlacement(other.doc, other.chassis, { kind: 'rack', rackId, positionU: 1, face: 'front' }, at())).not.toThrow();
    expect(() => setRackHeight(doc, rackId, 6, at())).not.toThrow();
  });

  it('dragged into the rack takes its unit as one undo step, and the undo puts it back in the strip', () => {
    const { doc, rackId, chassis } = withSpotUnknown();
    const placed = moveChassis(doc, chassis, rackId, 8, 'front', at());
    expect(placed.batches).toHaveLength(doc.batches.length + 1);
    const rack = viewOf(placed, []).racks.find((r) => r.id === rackId)!;
    expect(rack.spotUnknown).toBeUndefined();
    expect(rack.chassis.find((c) => c.id === chassis)).toMatchObject({ positionU: 8, heightU: 2 });

    const step = undoable(placed, ACTOR)[0]!;
    const undone = undo(placed, step.id, { actor: ACTOR, now: at().now });
    expect(viewOf(undone, []).racks.find((r) => r.id === rackId)!.spotUnknown?.map((c) => c.id)).toEqual([chassis]);
  });

  it('refuses a unit that is taken, as any move does', () => {
    const { doc, rackId, chassis } = withSpotUnknown();
    expect(() => moveChassis(doc, chassis, rackId, 5, 'front', at())).toThrow();
  });

  it('still holds its rack: a rack whose only device is spot unknown is not removed', () => {
    const { doc: withRack, rackId } = docWithRack();
    const withNas = addDevice(withRack, 'nas-01');
    const deviceId = withNas.nodes.find((n) => n.id.startsWith('device:'))!.id;
    const chassis = edgesOut(withNas, deviceId, 'HasChassis')[0]!.to;
    const doc = mountSpotUnknown(withNas, chassis, rackId, 1, at());
    expect(() => removeHolder(doc, rackId, at())).toThrow(HolderNotEmptyError);
  });
});
