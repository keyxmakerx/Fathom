import { describe, expect, it } from 'vitest';

import type { DesignSummary } from '../../api/designs';
import type { Scope } from '../../api/scopes';
import { emptyDocument } from '../../document/model';
import { addRoom, removeRoom } from '../../document/rooms';
import { roomLabel } from '../../print/labels';
import { parseScannedText } from '../phone/scan';
import { closetsOf, doorScan, doorScanNotice, sameRoomName } from './doorScan';

const OPTS = { actor: 'acct-test', now: 1_790_000_000_000 };
const ORIGIN = 'https://fathom.example.org';
const PLAN = '01JQZ0000000000000000000P1';
const SQUARE = [
  { x: 0, y: 0 },
  { x: 4000, y: 0 },
  { x: 4000, y: 3000 },
  { x: 0, y: 3000 },
];

const scope = (scopeId: string, parentScopeId: string | null, kind: string, displayName: string): Scope => ({
  scopeId,
  parentScopeId,
  kind,
  displayName,
  depth: parentScopeId ? 2 : 1,
  path: displayName,
  capability: 'read',
});
const design = (designId: string, scopeId: string, createdAtUnix: number): DesignSummary => ({
  designId,
  scopeId,
  createdAtUnix,
  createdBy: 'acct-test',
  capability: 'read',
  latestVersion: 1,
  name: null,
});

const SCOPES: Scope[] = [
  scope('site', null, 'site', 'Main campus'),
  scope('bldg', 'site', 'building', 'North'),
  scope('idf2', 'bldg', 'rack', 'IDF-2'),
  scope('idf3', 'bldg', 'rack', 'IDF-3'),
  scope('other-idf2', 'site', 'rack', 'IDF-2'),
];

function plan(label: string) {
  return addRoom(emptyDocument(), { label, floor: '2', corners: SQUARE }, OPTS);
}

describe('door labels (#378)', () => {
  it('a door label opens the closet named as the room, at its latest design', () => {
    const { doc, roomId } = plan('idf-2 ');
    const designs = [design('old', 'idf2', 100), design('new', 'idf2', 200), design('elsewhere', 'other-idf2', 300)];
    const result = doorScan(doc, roomId, 'bldg', SCOPES, designs);
    expect(result).toMatchObject({ kind: 'open', room: 'idf-2', closet: { scopeId: 'idf2' }, design: { designId: 'new' } });
  });

  it('matches only closets of the plan’s own building, as the building stop does', () => {
    expect(closetsOf(SCOPES, 'bldg').map((s) => s.scopeId)).toEqual(['idf2', 'idf3']);
    expect(sameRoomName(' IDF-2', 'idf-2 ')).toBe(true);
  });

  it('says why when there is nothing to open', () => {
    const named = plan('214');
    const noCloset = doorScan(named.doc, named.roomId, 'bldg', SCOPES, []);
    expect(noCloset).toEqual({ kind: 'no-closet', room: '214' });
    expect(doorScanNotice(noCloset as Exclude<typeof noCloset, { kind: 'open' }>)).toMatch(/214 has no closet folder/);

    const empty = plan('IDF-3');
    const noDesign = doorScan(empty.doc, empty.roomId, 'bldg', SCOPES, []);
    expect(noDesign).toMatchObject({ kind: 'no-design', closet: { scopeId: 'idf3' } });

    const gone = removeRoom(empty.doc, empty.roomId, OPTS);
    expect(doorScan(gone, empty.roomId, 'bldg', SCOPES, [])).toEqual({ kind: 'room-gone' });
  });

  it('the printed label carries the room, where it is, and a scan link to the room', () => {
    const { doc, roomId } = plan('IDF-2');
    const item = roomLabel({ id: roomId, label: 'IDF-2', floor: '2' }, { building: 'North', site: 'Main campus' }, ORIGIN, PLAN);
    expect(item).toMatchObject({ title: 'IDF-2', detail: 'North · Floor 2 · Main campus' });
    // A floor named in words reads as it is; no site, no trailing dot.
    expect(roomLabel({ id: roomId, label: 'IDF-2', floor: 'Ground' }, { building: 'North' }, ORIGIN, PLAN).detail).toBe('North · Ground');
    expect(parseScannedText(item.link, ORIGIN)).toEqual({ designId: PLAN, nodeId: roomId });
    expect(doorScan(doc, roomId, 'bldg', SCOPES, [design('d', 'idf2', 1)]).kind).toBe('open');
    // Nothing readable about the room rides in the code: only the design and node ids.
    expect(item.link).not.toMatch(/IDF/i);
  });
});
