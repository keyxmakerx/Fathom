// One line's serials, read with the phone (mockup inv-2p). The sheet and its reader are Fathom's
// own Scan sheet; what it reads goes through the redaction gate like anything pasted.

import { useState } from 'react';

import { ScanSheet } from '../phone/ScanSheet';
import { ModelAsk } from './Boxes';
import { redact } from './problems';
import { boxes, serialsOf, wasRedacted, type SlipDraft, type Tally, type Words } from './receiving';
import { SlipPhoto } from './SlipPhoto';

/** What to do with one read: the serial to keep, or why it is not kept. */
export function takeRead(read: string, clean: string, held: readonly string[]): { serial: string } | { refused: string } {
  if (read.includes('/scan#')) return { refused: 'That is a Fathom label, not a serial.' };
  if (wasRedacted(clean) || clean.trim() !== read.trim()) return { refused: 'That reads like a password or key, so it was not kept.' };
  const serial = clean.trim();
  if (/[\s,;]/.test(serial)) return { refused: 'A serial is one word. Nothing was added.' };
  if (held.some((x) => x.toUpperCase() === serial.toUpperCase())) return { refused: `${serial} is already read.` };
  return { serial };
}

export interface ScanLineProps {
  /** The purchase's name. */
  purchase: string;
  words: Words;
  title: string;
  name: string;
  condition: string;
  ordered: boolean;
  /** Owed before this slip; `null` when nobody has said. */
  owed: number | null;
  tally: Tally;
  draft: SlipDraft;
  edit: boolean;
  /** Changes what is kept now, however long ago the read was made. */
  onTally: (change: (tally: Tally) => Partial<Tally>) => void;
  onPhoto: (patch: Partial<Pick<SlipDraft, 'photo' | 'priced'>>) => void;
  onClose: () => void;
}

export function ScanLine({ purchase, words, title, name, condition, ordered, owed, tally, draft, edit, onTally, onPhoto, onClose }: ScanLineProps) {
  const [message, setMessage] = useState<string | null>(null);
  const b = boxes(tally);
  const read = b.serials.length;

  async function take(text: string) {
    setMessage(null);
    let clean: string;
    try {
      clean = await redact(text.trim());
    } catch {
      setMessage('That could not be checked for passwords, so it was not kept.');
      return;
    }
    onTally((now) => {
      const held = serialsOf(now.serials).serials;
      const got = takeRead(text, clean, held);
      if ('refused' in got) {
        setMessage(got.refused);
        return {};
      }
      return { serials: [...held, got.serial].join('\n') };
    });
  }

  const remove = (at: number) =>
    onTally((now) => ({ serials: serialsOf(now.serials).serials.filter((_, i) => i !== at).join('\n') }));

  const progress =
    tally.count.trim() !== ''
      ? `${read} of ${b.count ?? '?'} serials read`
      : `${read} ${read === 1 ? 'serial' : 'serials'} read${owed !== null && owed > 0 ? ` · ${owed} owed before this slip` : ''}`;

  return (
    <ScanSheet
      title={`Receive · ${purchase}`}
      message={message}
      onResult={(t) => void take(t)}
      onClose={onClose}
      lead={
        <div className="receive-scan">
          <p className="receive-scan__what">
            <strong>{title}</strong>
            {condition !== '' && ` · ${condition}`}
          </p>
          <p className="org-sub" role="status" data-testid="scan-progress">
            {progress}
            {b.none > 0 && ` · ${b.none} with no serial`}
          </p>
        </div>
      }
    >
      <div className="receive-scan" data-testid="receive-scan">
        <ModelAsk words={words} tally={tally} name={name} ordered={ordered} onPick={(box) => onTally(() => ({ box }))} />
        {read > 0 && (
          <ul className="receive-scan__reads">
            {[...b.serials].reverse().map((x, i) => (
              <li key={`${x}-${i}`}>
                <span className="org-mono">{x}</span>
                <span className="receive-scan__state">{read - 1 - i < (b.count ?? 0) ? 'Read' : 'Past the count'}</span>
                <button type="button" className="btn btn-small btn-quiet" aria-label={`Remove ${x}`} onClick={() => remove(read - 1 - i)}>
                  Remove
                </button>
              </li>
            ))}
          </ul>
        )}
        <button type="button" className="btn" onClick={() => onTally((now) => ({ none: (now.none === 'rest' ? 0 : now.none) + 1 }))}>
          No serial on this box
        </button>
        {tally.none !== 0 && (
          <button type="button" className="btn btn-quiet" onClick={() => onTally(() => ({ none: 0 }))}>
            Take back “no serial”
          </button>
        )}
        <SlipPhoto draft={draft} edit={edit} onChange={onPhoto} group="receive-scan-priced" />
        <button type="button" className="btn btn-main" onClick={onClose}>
          Done with this line
        </button>
        <p className="org-sub">Prices are not shown here.</p>
      </div>
    </ScanSheet>
  );
}
