// What a sample offers once open: "Try a question" (card nu-vlan A), the questions it was made to answer, each one
// click from a trace; and on the practice lab (card nu-why A), a note that sends the person to Checks.
import { CloseButton } from "../ui/NavButtons";
import { useEffect, useRef, useState } from "react";
import type { JSX } from "react";

import type { ReadyQuestion } from "../home/sampleQuestions";
import { usePhone } from "../phone/usePhone";

/** The card on the page now ("Try a question" or the practice note), or null. Both sit over the top left of the
 * drawing, so a fit of the drawing keeps clear of whichever is there. */
export function sampleCard(): HTMLElement | null {
  return document.querySelector<HTMLElement>(".trace-questions");
}

/** The card sits over the top left of the drawing, so it folds to its title row once the person clicks on the
 * drawing (the card itself, and a Diagram look, start folded when `folded` says so). Show opens it again.
 * `away` takes it off the page while something else has the canvas (an open device, a trace) without forgetting
 * that it was folded or hidden: Hide lasts the visit. */
export function ReadyQuestions({
  questions,
  onAsk,
  folded = false,
  away = false,
}: {
  questions: readonly ReadyQuestion[];
  onAsk: (q: ReadyQuestion) => void;
  folded?: boolean;
  away?: boolean;
}): JSX.Element | null {
  const [hidden, setHidden] = useState(false);
  // Sign-off batch 5: on a phone the card sits above the zoom bar, off the drawing, and starts folded to its title.
  const phone = usePhone();
  const [open, setOpen] = useState(!(folded || phone));
  const card = useRef<HTMLElement>(null);
  useEffect(() => setOpen(!(folded || phone)), [folded, phone]);
  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent) => {
      if (
        card.current != null &&
        e.target instanceof Node &&
        !card.current.contains(e.target)
      )
        setOpen(false);
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [open]);
  if (hidden || away || questions.length === 0) return null;
  return (
    <aside
      ref={card}
      className={
        open ? "trace-questions" : "trace-questions trace-questions--folded"
      }
      aria-label="Try a question"
      data-testid="ready-questions"
    >
      {/* UI review polish: folded, the card showed Show and Hide side by side, and Hide meant gone for good. The title
          now folds and unfolds the card; the × puts it away. */}
      <div className="trace-panel__head">
        <button
          type="button"
          className="trace-questions__fold"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          data-testid={open ? undefined : "ready-questions-show"}
        >
          <span aria-hidden="true">{open ? "▾" : "▸"}</span> Try a question
        </button>
        <CloseButton what="Try a question" title="Put these questions away" onClick={() => setHidden(true)} />
      </div>
      {open ? (
        <>
          <ul className="trace-suggest">
            {questions.map((q) => (
              <li key={q.ask}>
                <button
                  type="button"
                  className="trace-link"
                  onClick={() => onAsk(q)}
                >
                  {q.ask}
                </button>
              </li>
            ))}
          </ul>
          <p className="trace-muted trace-questions__hint">
            Each one traces the path and shows what the devices on it read.
          </p>
        </>
      ) : null}
    </aside>
  );
}

/** On the practice lab (card nu-why A): how many mistakes are hidden, and the way to Checks, which finds them. */
export function PracticeNote({
  count,
  onOpenChecks,
  away = false,
}: {
  count: number;
  onOpenChecks: () => void;
  away?: boolean;
}): JSX.Element | null {
  const [hidden, setHidden] = useState(false);
  if (hidden || away) return null;
  return (
    <aside
      className="trace-questions"
      aria-label="Practice home lab"
      data-testid="practice-note"
    >
      <div className="trace-panel__head">
        <span className="trace-questions__title">Practice home lab</span>
        <CloseButton what="Practice home lab" title="Put this note away" onClick={() => setHidden(true)} />
      </div>
      <p className="trace-questions__hint trace-questions__lead">
        {count === 1 ? "One mistake is" : `${count} mistakes are`} hidden in
        this network. Checks finds them; open each Why? to learn what went wrong
        and how to fix it. Your own designs are not touched.
      </p>
      <button type="button" className="trace-link" onClick={onOpenChecks}>
        Open Checks
      </button>
    </aside>
  );
}
