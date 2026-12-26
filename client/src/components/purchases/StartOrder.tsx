// "Start an order" beside the models below the level kept, for someone with Purchases Edit
// (ADR-0111). It carries the models and how many to a new purchase; nothing is saved here.

import { useContext, useEffect, useState } from 'react';

import { mayEdit } from '../../api/purchases';
import { CameFromContext } from './CameFrom';

export function StartOrder({ lines }: { lines: { model: string; quantity: number }[] }) {
  const access = useContext(CameFromContext);
  const levels = access?.levels;
  const wanted = lines.length > 0 && access?.onStartOrder !== undefined;
  const [edits, setEdits] = useState(false);
  useEffect(() => {
    if (!wanted || !levels) return;
    let live = true;
    void levels().then(
      (held) => live && setEdits(held !== null && mayEdit(held)),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [wanted, levels]);
  if (!wanted || !edits) return null;
  return (
    <button type="button" className="btn btn-small" onClick={() => access!.onStartOrder!(lines)}>
      Start an order
    </button>
  );
}
