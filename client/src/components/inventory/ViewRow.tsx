// One saved view under its kind in the side list, with its ⋯ menu (INV-1): a view of mine can be
// shared with everyone, renamed or removed; a shared one renamed or removed by its maker or a
// Steward (the server says which, and decides again). Rename is typed in place.

import { useRef, useState } from 'react';

import { ContextMenu } from '../drawing/ContextMenu';
import type { MenuItem } from '../drawing/contextMenuItems';
import type { SavedView } from './views';

export interface ViewActions {
  remove: (v: SavedView) => void;
  rename: (v: SavedView, name: string) => void;
  /** Absent when this person cannot share (no Draw). */
  share?: (v: SavedView) => void;
}

export interface ViewRowProps {
  view: SavedView;
  active: boolean;
  count: string;
  onOpen: () => void;
  actions: ViewActions;
}

/** What the ⋯ menu offers for a view; empty for a pinned view, or a shared one this person may not change. */
export function viewMenuItems(v: SavedView, actions: ViewActions, startRename: () => void): MenuItem[] {
  if (v.who === 'Pinned' || (v.who === 'Shared' && !v.mayChange)) return [];
  const items: MenuItem[] = [];
  if (v.who === 'Mine' && actions.share) items.push({ label: 'Share with everyone', onSelect: () => actions.share?.(v) });
  items.push({ label: 'Rename', onSelect: startRename });
  items.push({ label: 'Remove', danger: true, onSelect: () => actions.remove(v) });
  return items;
}

const WHO_WORD: Record<SavedView['who'], string> = { Pinned: 'Pinned', Mine: 'Mine', Shared: 'Shared' };

export function ViewRow({ view: v, active, count, onOpen, actions }: ViewRowProps) {
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState(v.name);
  const row = useRef<HTMLLIElement>(null);
  const items = viewMenuItems(v, actions, () => {
    setName(v.name);
    setNaming(true);
  });

  if (naming) {
    return (
      <li className="inventory-place__view-row" ref={row}>
        <form
          className="inventory-place__view-rename"
          onSubmit={(e) => {
            e.preventDefault();
            if (name.trim() !== '' && name.trim() !== v.name) actions.rename(v, name.trim());
            setNaming(false);
          }}
        >
          <input
            aria-label={`New name for ${v.name}`}
            value={name}
            maxLength={100}
            autoFocus
            onChange={(e) => setName(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                e.preventDefault();
                setNaming(false);
              }
            }}
          />
          <button type="submit">Rename</button>
        </form>
      </li>
    );
  }

  return (
    <li className="inventory-place__view-row" ref={row}>
      <button
        type="button"
        className={active ? 'inventory-place__view inventory-place__view--active' : 'inventory-place__view'}
        aria-current={active ? 'true' : undefined}
        onClick={onOpen}
      >
        <span>
          {v.name}
          <span className="inventory-place__who">{v.design ? 'This design' : WHO_WORD[v.who]}</span>
        </span>
        <span className="inventory-place__count">{count}</span>
      </button>
      {items.length > 0 ? (
        <button
          type="button"
          className="inventory-place__view-x"
          aria-label={`More for the view ${v.name}`}
          aria-haspopup="menu"
          aria-expanded={menuAt != null}
          onClick={(e) => {
            // The menu is placed in the side list's own box (it scrolls with the list), under the ⋯.
            const list = row.current?.closest('.inventory-place__rail');
            const at = list?.getBoundingClientRect();
            const b = e.currentTarget.getBoundingClientRect();
            setMenuAt(menuAt || !list || !at ? null : { x: b.right - at.left - 160, y: b.bottom - at.top + list.scrollTop });
          }}
        >
          ⋯
        </button>
      ) : null}
      {menuAt ? <ContextMenu x={menuAt.x} y={menuAt.y} items={items} onClose={() => setMenuAt(null)} /> : null}
    </li>
  );
}
