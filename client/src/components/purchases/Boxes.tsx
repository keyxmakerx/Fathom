// What one line or item needs said about its boxes: which model is in them, their serials, and
// the slip's own back-order count.

import { boxes, choiceWords, modelChoices, serialHints, type Tally, type Words } from './receiving';

export function ModelAsk({ words, tally, name, ordered, onPick }: { words: Words; tally: Tally; name: string; ordered: boolean; onPick: (box: string) => void }) {
  const choices = modelChoices(words);
  if (choices.length === 0 || (boxes(tally).count ?? 0) === 0) return null;
  return (
    <fieldset className="receive-ask">
      <legend className="receive-ask__legend">
        <strong>Two models are named on {name}.</strong> Which one is in the box?
      </legend>
      {choices.map((c) => (
        <label key={c.name} className="org-radio">
          <input type="radio" name={`receive-box-${name}`} checked={tally.box === c.name} onChange={() => onPick(c.name)} /> {choiceWords(c, ordered)}
        </label>
      ))}
    </fieldset>
  );
}

export interface SerialBoxProps {
  tally: Tally;
  name: string;
  onChange: (patch: Partial<Tally>) => void;
  /** A phone reads them with the camera, one line at a time. */
  onScan?: () => void;
}

export function SerialBox({ tally, name, onChange, onScan }: SerialBoxProps) {
  const b = boxes(tally);
  const hints = serialHints(b);
  const short = b.missing > 0 || b.extra.length > 0;
  return (
    <div className="receive-serials">
      <label className="org-field">
        <span className="receive-serials__say">
          Serials, one per box.{' '}
          {hints.map((h) => (
            <span key={h} className={short ? 'receive-serials__warn' : undefined}>
              {h}{' '}
            </span>
          ))}
        </span>
        <textarea className="org-input org-mono" rows={Math.min(8, Math.max(2, b.serials.length + 1))} aria-label={`Serials on ${name}`} placeholder="Type or paste" value={tally.serials} autoCapitalize="characters" autoCorrect="off" spellCheck={false} onChange={(e) => onChange({ serials: e.target.value })} />
      </label>
      {onScan && (
        <button type="button" className="btn" onClick={onScan}>
          Scan serials
        </button>
      )}
      <div className="receive-serials__foot">
        {(b.missing > 0 || b.none > 0 || tally.none === 'rest') && (
          <label className="org-radio">
            <input type="checkbox" checked={tally.none !== 0 && b.missing === 0} onChange={(e) => onChange({ none: e.target.checked ? 'rest' : 0 })} /> No serial on the other boxes
          </label>
        )}
        <label className="receive-serials__tocome">
          <span>Slip says still to come</span>
          <input className="org-input" type="text" inputMode="numeric" maxLength={6} aria-label={`Still to come on ${name}, as the slip says`} value={tally.toCome} onChange={(e) => onChange({ toCome: e.target.value })} />
        </label>
      </div>
    </div>
  );
}
