// Sign-off ui-r1-rules, "one page header": every Steward and Admin page opens the same way. Its title (the name it has
// in the list on the left), its actions at the right (the main one solid), and anything that explains it underneath.

import type { ReactNode } from 'react';

export interface PageHeaderProps {
  title: ReactNode;
  /** Buttons, the main one first and solid (`btn btn-main`). */
  actions?: ReactNode;
  /** One sentence under the title, muted. */
  lede?: ReactNode;
  testId?: string;
}

export function PageHeader({ title, actions, lede, testId }: PageHeaderProps) {
  return (
    <header className="page-head" data-testid={testId}>
      <div className="page-head__row">
        <h2 className="page-head__title">{title}</h2>
        {actions != null && <div className="page-head__actions">{actions}</div>}
      </div>
      {lede != null && <p className="page-head__lede">{lede}</p>}
    </header>
  );
}
