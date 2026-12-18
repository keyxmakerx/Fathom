// A doc's text box with the `[[` picker (#59, sign-off d59 "Type [[ and pick"): typing `[[` lists devices, racks,
// patch panels, cables, VLANs and docs matching what follows; picking one writes `[[<id>]]`, so the link follows the
// thing by id. "Insert live facts" writes a fact block for the thing the doc is about. While it is edited each
// reference reads as its name in one token, «fw-01» (`docTokens.ts`); what is stored is still Markdown by id.

import { useId, useRef, useState } from 'react';
import { MAX_BODY } from '../../document/docs';
import { factsText, openLinkBefore, type LinkTarget } from '../../document/docRefs';
import { fromEditable, toEditable, tokenStep, tokenToCut } from '../../document/docTokens';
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
  // The words the text box shows, and the stored reference each token stands for. Tokens are kept from one render to
  // the next, so one cut out and pasted back still finds its id.
  const tokens = useRef<ReadonlyMap<string, string>>(new Map());
  const shown = toEditable(value, api.refLabel, tokens.current);
  tokens.current = shown.tokens;
  const text = shown.text;
  /** Edited words to the stored text. */
  const store = (edited: string) => onChange(fromEditable(edited, tokens.current));

  const look = (text: string, caret: number) => {
    const o = openLinkBefore(text, caret);
    setOpen(o);
    setLit(0);
  };
  const put = (edited: string, caret: number) => {
    store(edited);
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
    const added = toEditable(`[[${t.id}]]`, api.refLabel, tokens.current);
    tokens.current = added.tokens;
    const link = added.text;
    const next = text.slice(0, open.start) + link + text.slice(caret);
    setOpen(null);
    put(next, open.start + link.length);
  };
  const insertFacts = (set: 'summary' | 'ports') => {
    if (!factsFor) return;
    const el = ref.current;
    const at = el ? el.selectionStart : text.length;
    const before = text.slice(0, at);
    const added = toEditable(factsText(factsFor.id, set), api.refLabel, tokens.current);
    tokens.current = added.tokens;
    const line = added.text;
    const lead = before === '' || before.endsWith('\n\n') ? '' : before.endsWith('\n') ? '\n' : '\n\n';
    const next = `${before}${lead}${line}\n\n${text.slice(at).replace(/^\n+/, '')}`;
    put(next, before.length + lead.length + line.length + 2);
  };

  return (
    <div className="docs-body-field">
      <label className="docs-field">
        <span>Text (Markdown)</span>
        <textarea
          ref={ref}
          value={text}
          rows={rows}
          maxLength={MAX_BODY}
          role="combobox"
          aria-expanded={open != null && options.length > 0}
          aria-controls={listId}
          aria-autocomplete="list"
          onChange={(e) => {
            store(e.target.value);
            look(e.target.value, e.target.selectionStart);
          }}
          onKeyDown={(e) => {
            // A token is one unit: Backspace and Delete take all of it, and the arrows step over it.
            const el = e.currentTarget;
            if (el.selectionStart === el.selectionEnd && !e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
              if (e.key === 'Backspace' || e.key === 'Delete') {
                const cut = tokenToCut(text, el.selectionStart, e.key);
                if (cut != null) {
                  e.preventDefault();
                  put(text.slice(0, cut.from) + text.slice(cut.to), cut.from);
                  return;
                }
              } else if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
                const to = tokenStep(text, el.selectionStart, e.key);
                if (to != null) {
                  e.preventDefault();
                  el.setSelectionRange(to, to);
                  return;
                }
              }
            }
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
          onClick={(e) => look(text, e.currentTarget.selectionStart)}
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
        Type [[ to link a device, rack, cable, VLAN or doc. It shows as its name in « » and is kept by id, so a rename never breaks it.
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
