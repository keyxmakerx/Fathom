// Sign-off ui-r1-rules, "Nav": one Back and one close, everywhere. Back is "← BACK", boxed, at the top left of
// whatever it leaves; × closes a popover, a dialog or a sheet. (› folds a side panel, Cancel sits only beside a
// form's own action, and Exit only ends a task mode: those stay with their owners.)

import type { ButtonHTMLAttributes, Ref } from 'react';

type Extra = Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'type' | 'children'> & { testId?: string; buttonRef?: Ref<HTMLButtonElement> };

/** "← Back", shown in small capitals. `to` names where it goes, for the tooltip. */
export function BackButton({ to, className, testId, buttonRef, title, ...rest }: Extra & { to?: string }) {
  return (
    <button
      type="button"
      ref={buttonRef}
      className={className != null ? `back-btn ${className}` : 'back-btn'}
      title={title ?? (to != null ? `Back to ${to}` : 'Back')}
      data-testid={testId}
      {...rest}
    >
      <span aria-hidden="true">←</span> Back
    </button>
  );
}

/** The × that closes a popover, a dialog or a sheet. `what` names it for a screen reader ("Close Share"). */
export function CloseButton({ what, className, testId, buttonRef, title, ...rest }: Extra & { what?: string }) {
  const label = what != null ? `Close ${what}` : 'Close';
  return (
    <button
      type="button"
      ref={buttonRef}
      className={className != null ? `close-x ${className}` : 'close-x'}
      aria-label={label}
      title={title ?? `${label} (Esc)`}
      data-testid={testId}
      {...rest}
    >
      <span aria-hidden="true">×</span>
    </button>
  );
}
