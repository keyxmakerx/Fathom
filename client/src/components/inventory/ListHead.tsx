// The list's heading: kind (and view), how many of how many, and saving the line as a view.

import { useState } from 'react';

export interface ListHeadProps {
  title: string;
  shown: number;
  total: number;
  /** The line differs from the view it came from. */
  edited: boolean;
  /** The view is mine, so "Save" can overwrite it. */
  canUpdate: boolean;
  hasQuery: boolean;
  onUpdate: () => void;
  /** `everyone`: shared with the organisation (INV-1); otherwise kept in this browser. */
  onSaveAs: (name: string, everyone: boolean) => void;
  /** Whether this person may share a view with everyone (they hold Draw). */
  canShare?: boolean;
}

const fmt = (n: number): string => n.toLocaleString('en-GB');

export function ListHead(props: ListHeadProps) {
  const { title, shown, total, edited, canUpdate, hasQuery, onUpdate, onSaveAs, canShare = false } = props;
  const [naming, setNaming] = useState(false);
  const [name, setName] = useState('');
  const [everyone, setEveryone] = useState(false);
  const under = title.split(' › ')[0];
  return (
    <div className="inv-head">
      <div className="inv-head__row">
        <h2 className="inv-head__title">{title}</h2>
        <span className="inv-head__count">
          {fmt(shown)} of {fmt(total)}
          {edited ? ' · edited' : ''}
        </span>
        <span className="inv-head__grow" />
        {edited && canUpdate ? (
          <button type="button" onClick={onUpdate}>
            Save
          </button>
        ) : null}
        {hasQuery ? (
          <button type="button" aria-expanded={naming} onClick={() => setNaming(!naming)}>
            Save as a view
          </button>
        ) : null}
      </div>
      {naming ? (
        <form
          className="inv-head__save"
          onSubmit={(e) => {
            e.preventDefault();
            onSaveAs(name, canShare && everyone);
            setName('');
            setEveryone(false);
            setNaming(false);
          }}
        >
          <input aria-label="View name" placeholder="Name this view" value={name} onChange={(e) => setName(e.currentTarget.value)} autoFocus />
          {canShare ? (
            <fieldset className="inv-head__who">
              <legend className="inv-head__who-legend">Who sees it</legend>
              <label>
                <input type="radio" name="inv-view-who" checked={!everyone} onChange={() => setEveryone(false)} /> Just me
              </label>
              <label>
                <input type="radio" name="inv-view-who" checked={everyone} onChange={() => setEveryone(true)} /> Everyone in the organisation
              </label>
            </fieldset>
          ) : null}
          <button type="submit">Save view</button>
          <span className="inv-head__hint">
            {everyone && canShare ? `Everyone in the organisation sees it under ${under}.` : `It appears under ${under} with its count. Kept in this browser, not in the design.`}
          </span>
        </form>
      ) : null}
    </div>
  );
}
