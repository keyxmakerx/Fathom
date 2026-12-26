// ADR-0110: something drawn that was not found stays drawn, with a mark and the day. "Found it" clears it.

import { useState } from 'react';

import { todayDay } from '../../document/stock';
import type { EditorActions } from './contract';
import './missing.css';

export function MissingMark({ id, since, actions }: { id: string; since: string | null | undefined; actions: EditorActions }) {
  const [asking, setAsking] = useState(false);
  const [day, setDay] = useState(() => todayDay());
  const [refusal, setRefusal] = useState<string | null>(null);
  const edit = actions.onEdit;
  const set = (value: string | null) => {
    const out = edit?.({ kind: 'missing', id, since: value });
    setRefusal(out?.refused ?? null);
    if (!out?.refused) setAsking(false);
  };
  if (!since && !edit) return null;
  return (
    <div className="missing-mark" data-testid="missing-mark">
      {since ? (
        <>
          <span className="missing-mark__words">Not found since {since}</span>
          {edit ? (
            <button type="button" onClick={() => set(null)}>
              Found it
            </button>
          ) : null}
        </>
      ) : asking ? (
        <form
          className="missing-mark__form"
          onSubmit={(e) => {
            e.preventDefault();
            if (day !== '') set(day);
          }}
        >
          <label className="missing-mark__day">
            Not found since
            <input type="date" value={day} onChange={(e) => setDay(e.target.value)} />
          </label>
          <button type="submit" disabled={day === ''}>
            Mark it
          </button>
          <button type="button" onClick={() => setAsking(false)}>
            Cancel
          </button>
        </form>
      ) : (
        <button type="button" className="btn-quiet" onClick={() => setAsking(true)}>
          Mark not found…
        </button>
      )}
      {refusal ? <span className="missing-mark__words">{refusal}</span> : null}
    </div>
  );
}
