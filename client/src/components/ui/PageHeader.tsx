// Sign-off ui-r1-rules, "one page header": every Steward and Admin page opens the same way. Its title (the name it has
// in the list on the left), its actions at the right (the main one solid), and anything that explains it underneath.
// ADR-0108: a page may keep a second line behind a "?" beside its title, so the lede stays one sentence.

import { useId, useState, type ReactNode } from 'react';

export interface PageHeaderProps {
  title: ReactNode;
  /** Buttons, the main one first and solid (`btn btn-main`). */
  actions?: ReactNode;
  /** One sentence under the title, muted. */
  lede?: ReactNode;
  /** Shown under the lede when the "?" beside the title is pressed. */
  tip?: ReactNode;
  testId?: string;
}

export function PageHeader({ title, actions, lede, tip, testId }: PageHeaderProps) {
  const [open, setOpen] = useState(false);
  const tipId = useId();
  return (
    <header className="page-head" data-testid={testId}>
      <div className="page-head__row">
        <h2 className="page-head__title">
          {title}
          {tip != null && (
            <button
              type="button"
              className="page-head__tip"
              aria-expanded={open}
              aria-controls={tipId}
              aria-label="More about this page"
              title="More about this page"
              onClick={() => setOpen((o) => !o)}
            >
              ?
            </button>
          )}
        </h2>
        {actions != null && <div className="page-head__actions">{actions}</div>}
      </div>
      {lede != null && <p className="page-head__lede">{lede}</p>}
      {tip != null && open && (
        <p className="page-head__tip-line" id={tipId}>
          {tip}
        </p>
      )}
    </header>
  );
}
