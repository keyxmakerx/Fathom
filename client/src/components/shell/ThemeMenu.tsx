import { useState } from 'react';

import { getThemeChoice, setThemeChoice, THEME_NAME, THEME_ORDER, type ThemeChoice } from '../../theme';
import '../../styles/theme-menu.css';

/** The account menu's Theme: Dark, Light or Follow my system, as one three-part control, the
 * current one lit (sign-off ui-r1-rules: the same control as the account page's Appearance). The
 * change shows at once; the menu stays open until it is closed. */
export function ThemeMenu() {
  const [choice, setChoice] = useState<ThemeChoice>(() => getThemeChoice());
  const pick = (next: ThemeChoice) => {
    setChoice(next);
    setThemeChoice(next);
  };
  return (
    <div className="theme-menu" role="group" aria-label="Theme">
      <div className="theme-menu__head">Theme</div>
      <div className="btn-group theme-menu__seg">
        {THEME_ORDER.map((value) => (
          <button
            key={value}
            type="button"
            role="menuitemradio"
            aria-checked={choice === value}
            className={choice === value ? 'theme-menu__opt is-on' : 'theme-menu__opt'}
            data-testid={`theme-${value}`}
            onClick={() => pick(value)}
          >
            {THEME_NAME[value]}
          </button>
        ))}
      </div>
    </div>
  );
}
