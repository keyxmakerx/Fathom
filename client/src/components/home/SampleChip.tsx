import { hint } from '../shell/hints';
import { BAR_HINT } from '../shell/hintWords';
import { Popover } from '../shell/Popover';

/** The bar's "Sample" chip (r30-small): says this design is the sample, a copy of the person's own in their Practice
 * space. Putting it back as it came is "Start again" in the design's name menu (sign-off ui-r1-sample A), one home for
 * the act instead of two. */
export function SampleChip({ canStartAgain = false }: { canStartAgain?: boolean }) {
  return (
    <Popover
      align="right"
      renderTrigger={({ open, triggerProps, triggerRef }) => (
        <button
          type="button"
          className="shell-chip"
          data-testid="sample-chip"
          aria-pressed={open}
          ref={(el) => {
            triggerRef.current = el;
          }}
          {...triggerProps}
          {...hint('Sample', BAR_HINT.sample)}
        >
          Sample
        </button>
      )}
    >
      <div className="sample-chip">
        <p>This is the sample home lab, a copy of your own in your Practice space. Change anything; nothing else is touched.</p>
        {canStartAgain && <p>To put it back as it came, choose Start again in the design name's menu.</p>}
      </div>
    </Popover>
  );
}
