// The list of sections down the left of Steward and Admin (ADR-0088 for Steward, ADR-0068 point 5
// for Admin): quiet groups, the current entry in bold with an ink bar. On a phone the list becomes
// one section picker at the top, so every page stays one tap away without a column eating the width.

import type { ReactNode } from 'react';
import './sideRail.css';

export interface SideRailItem<K extends string> {
  key: K;
  label: string;
  /** Drawn after the label in the list: a count, a "needs a look" dot, the Not finished mark. */
  mark?: ReactNode;
  /** Said after the label in the phone picker, where marks cannot be drawn ("2 need a look"). */
  pickerNote?: string;
  testId?: string;
}

export interface SideRailGroup<K extends string> {
  /** A label, not a control. Left out for a group of one at the top (Admin's Health). */
  heading?: string;
  items: readonly SideRailItem<K>[];
}

export interface SideRailProps<K extends string> {
  /** Names the list for a screen reader ("Steward", "Admin"). */
  label: string;
  groups: readonly SideRailGroup<K>[];
  current: K;
  onSelect: (key: K) => void;
}

export function SideRail<K extends string>({ label, groups, current, onSelect }: SideRailProps<K>) {
  return (
    <>
      <nav className="org-rail" aria-label={label}>
        {groups.map((group, i) => (
          <div className="org-rail__group" key={group.heading ?? `group-${i}`} role="group" aria-label={group.heading}>
            {group.heading && <div className="org-rail__heading">{group.heading}</div>}
            {group.items.map((item) => (
              <button
                key={item.key}
                type="button"
                className={current === item.key ? 'org-rail__item org-rail__item--on' : 'org-rail__item'}
                data-testid={item.testId}
                aria-current={current === item.key ? 'page' : undefined}
                onClick={() => onSelect(item.key)}
              >
                {item.label}
                {item.mark}
              </button>
            ))}
          </div>
        ))}
      </nav>
      <label className="side-rail__pick">
        <span className="vh">{label} section</span>
        <select value={current} onChange={(e) => onSelect(e.target.value as K)} data-testid="side-rail-pick">
          {groups.map((group, i) => (
            <optgroup key={group.heading ?? `group-${i}`} label={group.heading ?? label}>
              {group.items.map((item) => (
                <option key={item.key} value={item.key}>
                  {item.pickerNote ? `${item.label} (${item.pickerNote})` : item.label}
                </option>
              ))}
            </optgroup>
          ))}
        </select>
      </label>
    </>
  );
}

/** The small amber square beside an entry that needs a look. */
export function RailDot({ title }: { title: string }) {
  return <span className="side-rail__dot" role="img" aria-label={title} title={title} />;
}

/** An amber count beside an entry ("Security 2"). */
export function RailCount({ n, title }: { n: number; title: string }) {
  if (n <= 0) return null;
  return (
    <span className="side-rail__count" aria-label={title} title={title}>
      {n}
    </span>
  );
}
