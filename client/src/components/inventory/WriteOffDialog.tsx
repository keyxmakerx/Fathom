// Write off, or take out and keep as a spare (ADR-0110): one dialog for a whole device, one stock item and one
// fitted card or power supply. It changes nothing until the last button; the change is one undo step.

import { useId, useState } from 'react';

import { cascadeRemoval } from '../../document/cascade';
import { edgesIn, fieldValue, findNode, asString, type Document } from '../../document/model';
import {
  OFF_REASONS,
  OFF_REASON_LABEL,
  PART_LABEL,
  WIPED,
  WIPED_LABEL,
  deviceParts,
  itemTitle,
  partOf,
  placedWhere,
  stockItem,
  takeDeviceOutToStock,
  takeOutToStock,
  unitsOf,
  whereFitted,
  writeOff,
  type OffReason,
  type Wiped,
} from '../../document/stock';
import { VaultModal } from '../vault/Modal';
import '../vault/vault.css';
import './stock.css';

export type WriteOffTarget =
  /** `keep`: take it out and keep it as a spare instead of writing it off. */
  | { kind: 'device'; chassisId: string; keep?: boolean }
  | { kind: 'item'; itemId: string }
  /** A fitted card or power supply. */
  | { kind: 'part'; partId: string };

const read = (doc: Document, id: string, key: string): string | null => {
  const n = findNode(doc, id);
  return n ? (asString(fieldValue(n.fields, key)) ?? null) : null;
};

/** "It leaves Rack 2 and its 9 cables come off the drawing." */
function leavingWords(doc: Document, chassisId: string, one: boolean): string {
  const { deviceId, chassisIds } = unitsOf(doc, chassisId);
  const { nodeIds } = cascadeRemoval(doc, one ? chassisId : deviceId);
  const cables = [...nodeIds].filter((id) => id.startsWith('cable:')).length;
  const place = placedWhere(doc, chassisId).split(' · ')[0] ?? '';
  const off = cables === 1 ? 'its cable comes off the drawing' : `its ${cables} cables come off the drawing`;
  const lead = place === '' ? 'It comes off the drawing' : `It leaves ${place}`;
  const sentence = cables === 0 ? `${lead}.` : place === '' ? `${lead} with its ${cables === 1 ? 'cable' : `${cables} cables`}.` : `${lead} and ${off}.`;
  if (one) return `${sentence} The rest of ${deviceName(doc, chassisId)} stays.`;
  return chassisIds.length > 1 ? `${sentence} All ${chassisIds.length} units go, each with its own record.` : sentence;
}

function deviceName(doc: Document, chassisId: string): string {
  const deviceId = edgesIn(doc, chassisId, 'HasChassis')[0]?.from;
  return (deviceId ? read(doc, deviceId, 'Device.hostname') : null) ?? read(doc, chassisId, 'Chassis.model') ?? 'this device';
}

const WHICH = ['one', 'all'] as const;
const WHICH_LABEL: Record<(typeof WHICH)[number], string> = { one: 'Just this unit', all: 'Every unit' };

/** A unit of a pair or stack by its own name, or what tells it from the others. */
function unitName(doc: Document, chassisId: string): string {
  const own = read(doc, chassisId, 'Chassis.hostname');
  if (own !== null) return own;
  const what = read(doc, chassisId, 'Chassis.serial') ?? placedWhere(doc, chassisId);
  return what === '' ? `one unit of ${deviceName(doc, chassisId)}` : `the unit ${what} of ${deviceName(doc, chassisId)}`;
}

export function Chips<T extends string>({ label, values, words, chosen, onChoose }: { label: string; values: readonly T[]; words: Record<T, string>; chosen: T | null; onChoose: (v: T | null) => void }) {
  const id = useId();
  return (
    <div className="writeoff__group" role="group" aria-labelledby={id}>
      <span className="writeoff__label" id={id}>
        {label}
      </span>
      <div className="stock__chips">
        {values.map((v) => (
          <button key={v} type="button" className="stock__chip" aria-pressed={chosen === v} onClick={() => onChoose(chosen === v ? null : v)}>
            {words[v]}
          </button>
        ))}
      </div>
    </div>
  );
}

export function WriteOffDialog({
  doc,
  target,
  actor,
  onApply,
  onClose,
}: {
  doc: Document;
  target: WriteOffTarget;
  actor?: { actor?: string };
  onApply: (next: Document) => void;
  onClose: () => void;
}) {
  const item = target.kind === 'item' ? stockItem(doc, target.itemId) : null;
  const keep = target.kind === 'device' && target.keep === true;
  const [reason, setReason] = useState<OffReason | null>(null);
  const [wiped, setWiped] = useState<Wiped | null>(null);
  const [note, setNote] = useState(item?.note ?? '');
  const [count, setCount] = useState(String(item?.count ?? 1));
  const [choices, setChoices] = useState<Record<string, 'with' | 'keep'>>({});
  const [which, setWhich] = useState<(typeof WHICH)[number]>('one');
  const [error, setError] = useState<string | null>(null);

  // The thing can go while the dialog is open (someone else removed it): say so, change nothing.
  const gone =
    target.kind === 'item' ? item === null : findNode(doc, target.kind === 'device' ? target.chassisId : target.partId)?.absentSince !== undefined;
  if (gone) {
    return (
      <VaultModal title="It is not there any more" onClose={onClose} testId="write-off">
        <p>It was removed while this was open.</p>
        <div className="writeoff__foot">
          <button type="button" className="btn" onClick={onClose}>
            Close
          </button>
        </div>
      </VaultModal>
    );
  }

  const several = target.kind === 'device' && unitsOf(doc, target.chassisId).chassisIds.length > 1;
  const one = several && which === 'one';
  let title: string;
  let words: string;
  const record = 'The record stays under Written off, with its serial and history.';
  if (target.kind === 'device') {
    const name = one ? unitName(doc, target.chassisId) : deviceName(doc, target.chassisId);
    title = keep ? `Take out ${name} and keep it as a spare?` : `Write off ${name}?`;
    words = `${leavingWords(doc, target.chassisId, one)} ${keep ? 'It is kept as a spare, with its serial and history.' : record}`;
  } else if (target.kind === 'item') {
    title = `Write off ${itemTitle(item!)}${item!.serial ? ` ${item!.serial}` : ''}?`;
    words = record;
  } else {
    const p = partOf(doc, target.partId);
    const where = whereFitted(doc, target.partId);
    title = `Write off ${p?.model ?? (p ? PART_LABEL[p.part].toLowerCase() : 'this part')}?`;
    words = `${where ? `It comes out of ${where}.` : 'It comes off the drawing.'} ${record}`;
  }

  const parts = target.kind === 'device' ? deviceParts(doc, target.chassisId, one) : [];
  const counted = item !== null && item.count > 1;

  const commit = () => {
    try {
      const at = { ...actor };
      if (target.kind === 'device') {
        onApply(
          takeDeviceOutToStock(doc, target.chassisId, {
            ...at,
            state: keep ? 'spare' : 'retired',
            reason: reason ?? undefined,
            wiped: keep ? undefined : (wiped ?? undefined),
            note: keep ? undefined : note,
            parts: choices,
            onlyThisUnit: one,
          }).doc,
        );
      } else if (target.kind === 'item') {
        onApply(writeOff(doc, target.itemId, { reason: reason!, note, wiped: wiped ?? undefined, count: counted ? Number(count) : undefined }, at));
      } else {
        onApply(takeOutToStock(doc, target.partId, 'retired', { ...at, reason: reason ?? undefined, wiped: wiped ?? undefined, note }).doc);
      }
      onClose();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  return (
    <VaultModal title={title} onClose={onClose} testId="write-off">
      <p className="stock__note writeoff__words">{words}</p>
      {several ? <Chips label="Which" values={WHICH} words={WHICH_LABEL} chosen={which} onChoose={(v) => setWhich(v ?? which)} /> : null}
      {keep ? null : <Chips label="Why" values={OFF_REASONS} words={OFF_REASON_LABEL} chosen={reason} onChoose={setReason} />}
      {counted ? (
        <label className="stock__field">
          How many
          <input className="stock__input stock__input--num" type="number" min={1} max={item!.count} value={count} onChange={(e) => setCount(e.target.value)} />
        </label>
      ) : null}
      {keep ? null : (
        <>
          <label className="stock__field">
            Note, if you want one
            <input className="stock__input" value={note} onChange={(e) => setNote(e.target.value)} />
          </label>
          <Chips label="Data wiped before it left?" values={WIPED} words={WIPED_LABEL} chosen={wiped} onChoose={setWiped} />
        </>
      )}
      {parts.length > 0 ? (
        <fieldset className="stock__parts" data-testid="write-off-parts">
          <legend className="writeoff__label">{keep ? 'Fitted in it, and kept as spares too' : 'Fitted in it'}</legend>
          {parts.map((p) => {
            const name = [PART_LABEL[p.part], p.model, p.serial, p.where].filter(Boolean).join(' · ');
            return keep ? (
              <span key={p.id} className="writeoff__part">
                {name}
              </span>
            ) : (
              <label key={p.id} className="writeoff__part">
                <span>{name}</span>
                <select className="stock__input" value={choices[p.id] ?? 'with'} onChange={(e) => setChoices({ ...choices, [p.id]: e.target.value as 'with' | 'keep' })}>
                  <option value="with">Write off with it</option>
                  <option value="keep">Keep as a spare</option>
                </select>
              </label>
            );
          })}
        </fieldset>
      ) : null}
      {error ? <p className="stock__error">{error}</p> : null}
      <div className="writeoff__foot">
        <button type="button" className="btn" onClick={onClose}>
          {keep ? 'Leave it there' : 'Keep it'}
        </button>
        <button type="button" className={keep ? 'btn btn-main' : 'btn btn-danger writeoff__go'} disabled={!keep && reason === null} onClick={commit}>
          {keep ? 'Take it out' : 'Write it off'}
        </button>
      </div>
    </VaultModal>
  );
}
