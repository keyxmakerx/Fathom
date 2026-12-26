// ADR-0110: where the part that comes out of a swap goes. Asked at Done, with nothing chosen for the person.

import { useState } from 'react';

import type { MarkDoneOptions } from '../../document/plans';
import { OFF_REASONS, OFF_REASON_LABEL, WIPED, WIPED_LABEL, type OffReason, type OldPartTo, type Wiped } from '../../document/stock';
import { Chips } from '../inventory/WriteOffDialog';

const TO = ['spare', 'in_repair', 'retired'] as const;
const TO_LABEL: Record<(typeof TO)[number], string> = { spare: 'Keep as a spare', in_repair: 'Send for repair', retired: 'Write off' };

export function OldPartAsk({
  what,
  onDone,
  onCancel,
}: {
  /** The old part in words: "optic SFP-10G-SR DEMO-OPT-0001". */
  what: string;
  onDone: (old: Pick<MarkDoneOptions, 'oldPartTo' | 'reason' | 'wiped'>) => void;
  onCancel: () => void;
}) {
  const [to, setTo] = useState<OldPartTo | null>(null);
  const [reason, setReason] = useState<OffReason | null>(null);
  const [wiped, setWiped] = useState<Wiped | null>(null);
  const ready = to !== null && (to !== 'retired' || reason !== null);
  return (
    <form
      className="plans-form"
      data-testid="plans-old-part"
      onSubmit={(e) => {
        e.preventDefault();
        if (!ready) return;
        onDone(to === 'retired' ? { oldPartTo: to, reason: reason!, wiped: wiped ?? undefined } : { oldPartTo: to! });
      }}
    >
      <Chips label={`Where does the old ${what} go?`} values={TO} words={TO_LABEL} chosen={to as (typeof TO)[number] | null} onChoose={setTo} />
      {to === 'retired' ? (
        <>
          <Chips label="Why" values={OFF_REASONS} words={OFF_REASON_LABEL} chosen={reason} onChoose={setReason} />
          <Chips label="Data wiped before it left?" values={WIPED} words={WIPED_LABEL} chosen={wiped} onChoose={setWiped} />
        </>
      ) : null}
      <p className="plans-step__actions">
        <button type="submit" className="btn btn-main" disabled={!ready}>
          Mark done
        </button>
        <button type="button" className="btn" onClick={onCancel}>
          Cancel
        </button>
      </p>
    </form>
  );
}
