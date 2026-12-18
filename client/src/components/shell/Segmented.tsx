// A few choices drawn as the lens group is: one frame, the chosen one lit (UI rules round 1, one button family).
// The Diagram's By cable | By network, and on a phone Rack | Diagram, are this.

import { hint } from './hints';

export interface SegmentedProps<T extends string> {
  /** What the group chooses, for a screen reader. */
  label: string;
  options: readonly T[];
  words: Readonly<Record<T, string>>;
  /** One line on each choice, shown on hover. */
  why?: Readonly<Record<T, string>>;
  value: T;
  onChange: (next: T) => void;
  /** The group's test id; each button's is `${testId}-${option}`, unless `optionTestId` names it. */
  testId: string;
  optionTestId?: (option: T) => string;
}

export function Segmented<T extends string>({ label, options, words, why, value, onChange, testId, optionTestId }: SegmentedProps<T>) {
  return (
    <div className="shell-bar__lenses" role="group" aria-label={label} data-testid={testId}>
      {options.map((o) => (
        <button
          key={o}
          type="button"
          aria-pressed={o === value}
          className={o === value ? 'shell-lens shell-lens--on' : 'shell-lens'}
          data-testid={optionTestId ? optionTestId(o) : `${testId}-${o}`}
          {...(why ? hint(words[o], why[o]) : {})}
          onClick={() => onChange(o)}
        >
          {words[o]}
        </button>
      ))}
    </div>
  );
}
