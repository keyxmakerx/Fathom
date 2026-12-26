import { useEffect, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react';

/** Brings a details-panel tab forward: `detail.tab` is its id ("ports", "details"). */
export const SHOW_PANEL_TAB = 'fathom:panel-tab';

export function Field({ label, value }: { label: string; value: ReactNode }) {
  return (
    <div className="drawing-editor__field">
      <div className="drawing-editor__field-label">{label}</div>
      <div className="drawing-editor__field-value">{value}</div>
    </div>
  );
}

// UI-SPEC "Screens": first press on a value selects it, second press turns
// it into an input. Selected reads as `--surface` background with a
// `--rule-accent` (4px) ink rule on the left — `drawing.css`'s own tokens,
// applied inline because this file does not touch `drawing.css` (owned by
// the canvas builder this session).
const SELECTED_STYLE: CSSProperties = {
  display: 'inline-block',
  background: 'var(--surface)',
  borderLeft: 'var(--rule-accent) solid var(--ink)',
  paddingLeft: 'calc(var(--s2) - var(--rule-accent))',
  marginLeft: 'calc(-1 * var(--s2))',
  cursor: 'pointer',
};

const IDLE_STYLE: CSSProperties = {
  display: 'inline-block',
  borderLeft: 'var(--rule-accent) solid transparent',
  paddingLeft: 'calc(var(--s2) - var(--rule-accent))',
  marginLeft: 'calc(-1 * var(--s2))',
  cursor: 'pointer',
};

export const TYPED_NOTE_STYLE: CSSProperties = {
  fontSize: 'var(--t-micro)',
  color: 'var(--muted)',
  lineHeight: 1.4,
};

// UI-SPEC "Cables": "A risk colour is only ever a bordered wash with words
// in it — never bare coloured text." A refused edit is exactly that risk —
// same `--danger`/`--danger-wash` tokens `racks.css`'s
// `.racks-place__refusal` already uses for the server's own refusal path,
// applied inline because this file does not touch `drawing.css` (see the
// file header).
export const CAUTION_STYLE: CSSProperties = {
  display: 'block',
  marginTop: 'var(--s1)',
  border: 'var(--rule-hair) solid var(--danger)',
  background: 'var(--danger-wash)',
  color: 'var(--danger)',
  padding: 'var(--s1) var(--s2)',
  fontSize: 'var(--t-micro)',
};

type FieldState = 'idle' | 'selected' | 'editing';

interface EditableValueProps {
  value: string;
  /** What is read at rest, when it differs from what is typed (a date). */
  shown?: string;
  placeholder: string;
  placeholderClassName?: string;
  editorKind: 'text' | 'select' | 'date';
  options?: readonly string[];
  /** Returns the refusal beside a value the schema refused
   * (`EditorActions.onEdit`, `contract.ts`) — see its doc for why this is a
   * return value and not a callback. `undefined` when the caller holds no
   * `EditorActions.onEdit` at all (ADR-0052 §5's view-only rendering) — the
   * field then never becomes selectable or editable, only ever the plain
   * text `hasValue ? value : placeholder` already read for the idle state. */
  onCommit: ((raw: string | null) => { refused: string } | void) | undefined;
}

/**
 * One field of the one editor (ADR-0046 §2): idle -> click selects it ->
 * click again edits it. Enter or blur commits; Escape reverts without
 * committing. A `select` (for `Device.role`) commits on choice — there is no
 * free-text value to refuse there, the schema's own enum is the option list.
 *
 * ADR-0052 §5: `onCommit == null` (a reader, no `EditorActions.onEdit`) is
 * read-only — the click handler that would move it out of `idle` is simply
 * not attached, so `state` can never reach `'selected'`/`'editing'` and no
 * `<input>`/`<select>` is ever rendered, only the same text a writer sees at
 * rest.
 */
export function EditableValue({ value, shown, placeholder, placeholderClassName, editorKind, options, onCommit }: EditableValueProps) {
  const [state, setState] = useState<FieldState>('idle');
  const [draft, setDraft] = useState(value);
  const [refusal, setRefusal] = useState<string | null>(null);
  const readOnly = onCommit == null;

  // The document changed under us (a save applied, or a refusal left it as
  // it was) — pick up the authoritative value whenever this field is not
  // mid-edit.
  useEffect(() => {
    if (state !== 'editing') setDraft(value);
  }, [value, state]);

  // The field's own authoritative value moved under us — a save applied, a
  // different edit landed, or this is a fresh selection entirely. Whatever
  // refusal was showing no longer describes the current value, so it
  // clears with it rather than lingering as a stale caution.
  useEffect(() => {
    setRefusal(null);
  }, [value]);

  function commit(raw: string) {
    if (!onCommit) return; // unreachable in practice — see `readOnly`, below
    const trimmed = raw.trim();
    const result = onCommit(trimmed.length > 0 ? trimmed : null);
    if (result?.refused) {
      setRefusal(result.refused);
      setState('selected');
      return;
    }
    setRefusal(null);
    setState('idle');
  }

  function revert() {
    setDraft(value);
    setRefusal(null);
    setState('selected');
  }

  if (state === 'editing' && !readOnly) {
    if (editorKind === 'select') {
      return (
        <select
          autoFocus
          className="drawing-editor__field-value"
          value={draft}
          onChange={(e) => commit(e.target.value)}
          onBlur={() => setState('selected')}
          onKeyDown={(e: KeyboardEvent<HTMLSelectElement>) => {
            if (e.key === 'Escape') revert();
          }}
        >
          <option value="" />
          {(options ?? []).map((opt) => (
            <option key={opt} value={opt}>
              {opt}
            </option>
          ))}
        </select>
      );
    }
    return (
      <input
        autoFocus
        type={editorKind === 'date' ? 'date' : undefined}
        className="drawing-editor__field-value"
        value={draft}
        onChange={(e) => {
          setDraft(e.target.value);
          setRefusal(null);
        }}
        onKeyDown={(e: KeyboardEvent<HTMLInputElement>) => {
          if (e.key === 'Enter') commit(draft);
          else if (e.key === 'Escape') revert();
        }}
        onBlur={() => commit(draft)}
      />
    );
  }

  const hasValue = value.length > 0;
  return (
    <>
      <span
        style={readOnly ? undefined : state === 'selected' ? SELECTED_STYLE : IDLE_STYLE}
        className={hasValue ? undefined : placeholderClassName}
        onClick={readOnly ? undefined : () => setState(state === 'selected' ? 'editing' : 'selected')}
      >
        {hasValue ? (shown ?? value) : placeholder}
      </span>
      {refusal != null ? <div style={CAUTION_STYLE}>{refusal}</div> : null}
    </>
  );
}

/** A supply's remove/fit action (ADR-0050 §4) — the same idle/refused shape
 * `EditableValue` uses (`CAUTION_STYLE`), but for a one-shot command rather
 * than a typed value: `onCommit` calls straight through to
 * `EditorActions.onEdit` and shows whatever refusal comes back
 * (`document/supplies.ts`'s `UnknownSlotError`/`SlotAlreadyFittedError`/
 * `FixedSlotError`, via `racks/RacksPlace.tsx`'s own `refusalFor`) beside
 * the button, the same way a refused field edit shows beside its field. */
export function SupplyAction({
  label,
  onCommit,
  className,
}: {
  label: string;
  className?: string;
  /** `undefined` when the caller holds no `EditorActions.onEdit`
   * (ADR-0052 §5) — nothing renders at all, "no actions" rather than a
   * disabled button, since there is no refusal to show for a click that
   * would never happen. */
  onCommit: (() => { refused: string } | void) | undefined;
}) {
  const [refusal, setRefusal] = useState<string | null>(null);
  if (!onCommit) return null;
  return (
    <>
      <button
        type="button"
        className={className ?? (label.startsWith('Remove') ? 'btn-danger' : undefined)}
        onClick={() => {
          const result = onCommit();
          setRefusal(result?.refused ?? null);
        }}
      >
        {label}
      </button>
      {refusal != null ? <div style={CAUTION_STYLE}>{refusal}</div> : null}
    </>
  );
}
