// Sign-off ui-r1-rules, "one key-saving step": a secret Fathom shows once (first run's recovery codes, an
// organisation's recovery key, the vault's Emergency Kit) is saved the same way everywhere. Copy, Download, Print,
// in that order; then a tick, "I have saved this"; then Continue, which waits for the tick.

import { useState } from 'react';

import '../../styles/signin.css';

export interface KeySaveActionsProps {
  /** What Copy puts on the clipboard. Absent, `onCopy` does it. */
  copyText?: string;
  onCopy?: () => void;
  /** Held by the caller when it copies for itself. */
  copied?: boolean;
  onDownload: () => void;
  onPrint: () => void;
  disabled?: boolean;
  className?: string;
}

/** Copy, Download, Print. */
export function KeySaveActions({ copyText, onCopy, copied: copiedOutside, onDownload, onPrint, disabled = false, className }: KeySaveActionsProps) {
  const [copiedHere, setCopiedHere] = useState(false);
  const copied = copiedOutside ?? copiedHere;
  const copy = () => {
    if (onCopy != null) onCopy();
    else if (copyText != null) void navigator.clipboard?.writeText(copyText).then(() => setCopiedHere(true));
  };
  return (
    <div className={className != null ? `key-save__actions ${className}` : 'key-save__actions'}>
      <button type="button" className="btn" onClick={copy} disabled={disabled}>
        {copied ? 'Copied' : 'Copy'}
      </button>
      <button type="button" className="btn" onClick={onDownload} disabled={disabled}>
        Download
      </button>
      <button type="button" className="btn" onClick={onPrint} disabled={disabled}>
        Print
      </button>
    </div>
  );
}

export interface KeySaveConfirmProps {
  saved: boolean;
  onSavedChange: (saved: boolean) => void;
  /** "I have saved this." unless the secret is plural. */
  savedLabel?: string;
  onContinue: () => void;
  /** Shown on Continue while it works ("Claiming…"). */
  busyLabel?: string;
  busy?: boolean;
  /** True once Continue must not be pressed again (a lost answer). */
  locked?: boolean;
  tickTestId?: string;
  continueTestId?: string;
  /** On a sign-in card, Continue is the card's own wide button (`signin__submit`). */
  onCard?: boolean;
}

/** The tick and Continue. The tick is a button with the checkbox role: `design/tokens.css` sets `appearance: none`
 * on every input, and the box drawn here is the same control a screen reader reads through `aria-checked`. */
export function KeySaveConfirm({ saved, onSavedChange, savedLabel = 'I have saved this.', onContinue, busyLabel, busy = false, locked = false, tickTestId, continueTestId, onCard = false }: KeySaveConfirmProps) {
  return (
    <>
      <button
        type="button"
        role="checkbox"
        aria-checked={saved}
        className={saved ? 'signin__toggle signin__toggle--on key-save__tick' : 'signin__toggle key-save__tick'}
        onClick={() => onSavedChange(!saved)}
        disabled={busy}
        data-testid={tickTestId}
      >
        <span className="signin__toggle-box" aria-hidden="true">
          {saved ? '✓' : ''}
        </span>
        <span>{savedLabel}</span>
      </button>
      <button type="button" className={onCard ? 'signin__submit key-save__go' : 'btn btn-main key-save__go'} disabled={!saved || busy || locked} onClick={onContinue} data-testid={continueTestId}>
        {busy && busyLabel != null ? busyLabel : 'Continue'}
      </button>
    </>
  );
}
