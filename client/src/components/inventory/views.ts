// Saved views: a kind, a filter line and a sort, kept under the kind in the side list.
//   Pinned  - ours, built in: questions that need no setting up.
//   Mine    - saved by this person, kept in this browser (localStorage).
//   Shared  - saved for everyone in the organisation (INV-1, migration 0105), or for everyone who can read
//             this design (d48), kept on the server.

import type { ServerView } from '../../api/sharedViews';
import type { SortKey } from './listState';
import { saveJsonPref } from '../../prefs';

export type Who = 'Mine' | 'Shared' | 'Pinned';

export interface SavedView {
  id: string;
  kind: string;
  name: string;
  q: string;
  sorts: SortKey[];
  who: Who;
  /** Shared only: the server's id, and whether this person may rename or remove it. */
  serverId?: string;
  mayChange?: boolean;
  /** Shared with this design only, not the whole organisation. */
  design?: string;
}

const pinned = (kind: string, id: string, name: string, q: string, sorts: SortKey[] = []): SavedView => ({ id: `pin:${id}`, kind, name, q, sorts, who: 'Pinned' });

/** Only fields that exist in the schema and in this list's columns. */
export const PINNED_VIEWS: readonly SavedView[] = [
  // "Not placed", not "Not in a rack": a device on a shelf, wall or desk is placed, and the view rightly leaves it out.
  pinned('devices', 'dev-unplaced', 'Not placed', 'where:empty'),
  pinned('devices', 'dev-no-mgmt', 'No mgmt address', 'mgmt:empty'),
  pinned('devices', 'dev-no-serial', 'No serial', 'serial:empty'),
  pinned('ports', 'port-free', 'Not cabled', 'cable:empty'),
  pinned('ports', 'port-uplink', 'Uplinks', 'uplink:yes'),
  pinned('racks', 'rack-nearly-full', 'Nearly full', 'free<=4'),
  pinned('racks', 'rack-empty', 'Empty', 'devices:0'),
  pinned('cables', 'cab-unlabelled', 'Unlabelled', 'name:empty'),
  pinned('cables', 'cab-no-length', 'No length', 'length:empty'),
  pinned('cables', 'cab-fibre', 'Fibre', 'kind:fibre'),
];

const STORE = 'fathom.inventory.views';

export function parseMine(raw: string | null): SavedView[] {
  if (!raw) return [];
  try {
    const v: unknown = JSON.parse(raw);
    if (!Array.isArray(v)) return [];
    return v.filter(
      (x): x is SavedView =>
        typeof x === 'object' && x !== null && typeof x.id === 'string' && typeof x.kind === 'string' && typeof x.name === 'string' && typeof x.q === 'string' && Array.isArray(x.sorts),
    ).map((x) => ({ ...x, who: 'Mine' as const }));
  } catch {
    return [];
  }
}

export function loadMine(): SavedView[] {
  try {
    return parseMine(window.localStorage.getItem(STORE));
  } catch {
    return [];
  }
}

export function saveMine(views: readonly SavedView[]): void {
  saveJsonPref(STORE, views.filter((v) => v.who === 'Mine'));
}

export function addMine(views: readonly SavedView[], kind: string, name: string, q: string, sorts: readonly SortKey[], id: string): SavedView[] {
  const clean = name.trim() || 'My view';
  return [...views.filter((v) => !(v.who === 'Mine' && v.kind === kind && v.name === clean)), { id, kind, name: clean, q, sorts: [...sorts], who: 'Mine' }];
}

/** The server's list as views. Their ids carry a prefix so one can never be taken for a Mine or Pinned id in the address. */
export function fromServer(list: readonly ServerView[]): SavedView[] {
  return list.map((v) => ({ id: `shared:${v.id}`, kind: v.kind, name: v.name, q: v.q, sorts: [...v.sorts], who: 'Shared' as const, serverId: v.id, mayChange: v.mayChange, ...(v.design ? { design: v.design } : {}) }));
}

/** A shared view renamed: the server gave it a new id, so it is replaced where it stood. */
export function replaceShared(views: readonly SavedView[], oldServerId: string, next: ServerView): SavedView[] {
  const [made] = fromServer([next]);
  return views.map((v) => (v.serverId === oldServerId ? made! : v));
}

export const renameMine = (views: readonly SavedView[], id: string, name: string): SavedView[] =>
  views.map((v) => (v.id === id && v.who === 'Mine' ? { ...v, name: name.trim() || v.name } : v));

export const removeMine = (views: readonly SavedView[], id: string): SavedView[] => views.filter((v) => v.id !== id);

export const updateMine = (views: readonly SavedView[], id: string, q: string, sorts: readonly SortKey[]): SavedView[] =>
  views.map((v) => (v.id === id && v.who === 'Mine' ? { ...v, q, sorts: [...sorts] } : v));

/** Everything a kind shows under it: pinned first, then mine, then shared. */
export function viewsFor(all: readonly SavedView[], kind: string): SavedView[] {
  const order: Record<Who, number> = { Pinned: 0, Mine: 1, Shared: 2 };
  return all.filter((v) => v.kind === kind).sort((a, b) => order[a.who] - order[b.who]);
}
