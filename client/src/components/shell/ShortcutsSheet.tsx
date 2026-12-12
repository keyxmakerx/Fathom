import { useRef } from 'react';

import { useGhostRef } from './ghost';
import { SHORTCUTS, SHORTCUT_GROUPS, capsFor, isMac } from './shortcuts';
import '../../styles/palette.css';
import { useModal } from './useModal';
import { CloseButton } from '../ui/NavButtons';

/** "Keyboard shortcuts": every shortcut in the one table, grouped. Esc or a click outside closes it. */
export function ShortcutsSheet({ onClose }: { onClose: () => void }) {
  const sheetRef = useRef<HTMLDivElement>(null);
  const scrimRef = useGhostRef<HTMLDivElement>();
  const mac = isMac();

  useModal(sheetRef, onClose, { focus: 'container' });

  return (
    <div ref={scrimRef} className="float-scrim" onPointerDown={onClose}>
      <div
        ref={sheetRef}
        className="float-sheet shortcuts-sheet"
        role="dialog"
        aria-modal="true"
        aria-label="Keyboard shortcuts"
        tabIndex={-1}
        onPointerDown={(event) => event.stopPropagation()}
      >
        <div className="float-sheet__head">
          <h2 className="float-sheet__title">Keyboard shortcuts</h2>
          <CloseButton className="float-sheet__close" what="Keyboard shortcuts" onClick={onClose} />
        </div>
        <div className="shortcuts-sheet__body">
          {SHORTCUT_GROUPS.map((group) => (
            <section key={group} className="shortcuts-sheet__group" aria-label={group}>
              <h3 className="shortcuts-sheet__heading">{group}</h3>
              <dl className="shortcuts-sheet__list">
                {SHORTCUTS.filter((s) => s.group === group).map((s) => (
                  <div key={s.id} className="shortcuts-sheet__row">
                    <dt className="shortcuts-sheet__keys">
                      {capsFor(s.keys, mac).map((cap, i) => (
                        <kbd key={`${cap}-${i}`} className="shortcuts-sheet__cap">
                          {cap}
                        </kbd>
                      ))}
                    </dt>
                    <dd className="shortcuts-sheet__what">{s.what}</dd>
                  </div>
                ))}
              </dl>
            </section>
          ))}
        </div>
      </div>
    </div>
  );
}
