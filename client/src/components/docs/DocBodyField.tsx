// A doc's text box with the `[[` picker (#59, sign-off d59 "Type [[ and pick"): typing `[[` lists devices, racks,
// patch panels, cables, VLANs and docs matching what follows; picking one writes `[[<id>]]`, so the link follows the
// thing by id. "Insert live facts" writes a fact block for the thing the doc is about.

import { useId, useRef, useState } from 'react';
import { MAX_BODY } from '../../document/docs';
import { factsText, openLinkBefore, type LinkTarget } from '../../document/docRefs';
import type { DocsApi } from './context';

export function DocBodyField({
  api,
  value,
  onChange,
  onPaste,
  disabled,
  rows,
  docId,
  factsFor,
}: {
  api: DocsApi;
  value: string;
  onChange: (v: string) => void;
  onPaste: () => void;
  disabled: boolean;
  rows: number;
  /** The doc being edited, left out of the picker so it cannot link to itself. */
  docId?: string;
  /** A device or rack the doc is about: offered as a live fact block. */
  factsFor?: { id: string; device: boolean };
}) {
  const ref = useRef<HTMLTextAreaElement>(null);
  const listId = useId();
  const [open, setOpen] = useState<{ start: number; query: string } | null>(null);
  const [lit, setLit] = useState(0);
  const options: LinkTarget[] = open ? api.targets(open.query, docId) : [];

  const look = (text: string, caret: number) => {
    const o = openLinkBefore(text, caret);
    setOpen(o);
    setLit(0);
  };
  const put = (text: string, caret: number) => {
    onChange(text);
    requestAnimationFrame(() => {
      const el = ref.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(caret, caret);
    });
  };
  const pick = (t: LinkTarget) => {
    const el = ref.current;
    if (!open || !el) return;
    const caret = el.selectionStart;
    const link = `[[${t.id}]]`;
    const next = value.slice(0, open.start) + link + value.slice(caret);
    setOpen(null);
    put(next, open.start + link.length);
  };
  const insertFacts = (set: 'summary' | 'ports') => {
    if (!factsFor) return;
    const el = ref.current;
    const at = el ? el.selectionStart : value.length;
    const before = value.slice(0, at);
    const line = factsText(factsFor.id, set);
    const lead = before === '' || before.endsWith('\n\n') ? '' : before.endsWith('\n') ? '\n' : '\n\n';
    const next = `${before}${lead}${line}\n\n${value.slice(at).replace(/^\n+/, '')}`;
    put(next, before.length + lead.length + line.length + 2);
  };

  return (
    <div className="docs-body-field">
      <label className="docs-field">
        <span>Text (Markdown)</span>
        <textarea
          ref={ref}
          value={value}
          rows={rows}
          maxLength={MAX_BODY}
          role="combobox"
          aria-expanded={open != null && options.length > 0}
          aria-controls={listId}
          aria-autocomplete="list"
          onChange={(e) => {
            onChange(e.target.value);
            look(e.target.value, e.target.selectionStart);
          }}
          onKeyDown={(e) => {
            if (!open || options.length === 0) return;
            if (e.key === 'ArrowDown') {
              e.preventDefault();
              setLit((i) => (i + 1) % options.length);
            } else if (e.key === 'ArrowUp') {
              e.preventDefault();
              setLit((i) => (i - 1 + options.length) % options.length);
            } else if (e.key === 'Enter' || e.key === 'Tab') {
              e.preventDefault();
              pick(options[Math.min(lit, options.length - 1)]!);
            } else if (e.key === 'Escape') {
              e.preventDefault();
              e.stopPropagation();
              setOpen(null);
            }
          }}
          onClick={(e) => look(value, e.currentTarget.selectionStart)}
          onBlur={() => setTimeout(() => setOpen(null), 150)}
          onPaste={onPaste}
          onDrop={onPaste}
          disabled={disabled}
        />
      </label>
      {open != null ? (
        <ul className="docs-picker" id={listId} role="listbox" aria-label="Link to">
          {options.length === 0 ? (
            <li className="docs-picker__none">Nothing called "{open.query}" in this design.</li>
          ) : (
            options.map((t, i) => (
              <li key={t.id} role="option" aria-selected={i === lit}>
                <button type="button" className="docs-picker__item" onMouseDown={(e) => e.preventDefault()} onClick={() => pick(t)}>
                  <span>{t.label}</span>
                  <span className="docs-picker__what">{t.what}</span>
                </button>
              </li>
            ))
          )}
        </ul>
      ) : null}
      <p className="docs-note">
        Type [[ to link a device, rack, cable, VLAN or doc. The link follows it by id, so a rename never breaks it.
      </p>
      {factsFor ? (
        <div className="btn-group docs-insert">
          <button type="button" disabled={disabled} onClick={() => insertFacts('summary')}>
            Insert live facts
          </button>
          {factsFor.device ? (
            <button type="button" disabled={disabled} onClick={() => insertFacts('ports')}>
              Insert ports in use
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
