// ADR-0061 §7: the card a pasted config opens, after the gate and before
// anything is stored. It shows what was read, what the gate destroyed (counts
// by kind, never values) and the one choice: attach to the same-named device,
// or add a new one. Cancelling stores nothing.
import { useEffect, useRef, useState, type JSX } from 'react';

import type { DockerRead } from '../../engine/engine';
import type { PastePlatform } from '../../engine/frames';
import { destroyedText, PLATFORM_WORDS, type PastePreview } from './pasteConfig';
import { useGhostRef } from '../shell/ghost';
import './paste.css';

export type PasteState =
  | { kind: 'ask' }
  | { kind: 'reading' }
  | { kind: 'which'; candidates: PastePlatform[] }
  | { kind: 'card'; preview: PastePreview; base: unknown; /** The version it was read with, when there is something to say (`readingLine`). */ reading?: string | null }
  | { kind: 'refused'; message: string }
  /** MOD-8: Docker output, read; `DockerCard` draws this one, not `PasteCard`. */
  | { kind: 'docker'; read: DockerRead };

export interface PasteCardProps {
  state: PasteState;
  /** The text typed or pasted into the card's own box, when the clipboard could not be read for it. */
  onText: (text: string) => void;
  /** The answer to "which device is this from?". */
  onPlatform: (platform: PastePlatform) => void;
  onChoose: (choice: 'attach' | 'add') => void;
  onCancel: () => void;
}

const SHOWN = 10;

export function PasteCard({ state, onText, onPlatform, onChoose, onCancel }: PasteCardProps): JSX.Element {
  const [text, setText] = useState('');
  const preview = state.kind === 'card' ? state.preview : null;
  const canAttach = preview?.attachDoc != null;
  const [choice, setChoice] = useState<'attach' | 'add'>(canAttach ? 'attach' : 'add');
  const ref = useRef<HTMLDivElement>(null);
  const cardRef = useGhostRef(ref);

  useEffect(() => setChoice(canAttach ? 'attach' : 'add'), [canAttach]);
  useEffect(() => {
    ref.current?.querySelector<HTMLElement>('textarea, button')?.focus();
  }, [state.kind]);
  useEffect(() => {
    // Escape closes only the top thing: this card, not the selection under it as well.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      onCancel();
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [onCancel]);

  const total = preview?.destroyed.reduce((n, d) => n + d.count, 0) ?? 0;

  return (
    <div className="paste-card" role="dialog" aria-label="Paste a config" ref={cardRef} data-testid="paste-card">
      <div className="paste-card__head">Paste a config</div>

      {state.kind === 'ask' && (
        <>
          <p className="paste-card__note">Paste the config here. It goes through the gate on this page before anything is stored.</p>
          <textarea className="paste-card__box" rows={8} value={text} onChange={(e) => setText(e.target.value)} placeholder="paste a config" spellCheck={false} autoComplete="off" autoCorrect="off" autoCapitalize="off" />
          <div className="paste-card__actions">
            <button type="button" onClick={() => {
                if (text.trim() === '') return;
                const t = text;
                setText('');
                onText(t);
              }} disabled={text.trim() === ''}>
              Read it
            </button>
            <button type="button" onClick={onCancel}>Cancel</button>
          </div>
        </>
      )}

      {state.kind === 'reading' && <p className="paste-card__note">Reading it through the gate…</p>}

      {state.kind === 'which' && (
        <>
          <p className="paste-card__note">Which device is this from?</p>
          <div className="paste-card__actions">
            {state.candidates.map((p) => (
              <button type="button" key={p} onClick={() => onPlatform(p)}>{PLATFORM_WORDS[p]}</button>
            ))}
            <button type="button" onClick={onCancel}>Cancel</button>
          </div>
        </>
      )}

      {state.kind === 'refused' && (
        <>
          <p className="paste-card__refusal">{state.message}</p>
          <div className="paste-card__actions">
            <button type="button" onClick={onCancel}>Close</button>
          </div>
        </>
      )}

      {preview && (
        <>
          <dl className="paste-card__read">
            <dt>Hostname</dt>
            <dd>{preview.hostname || 'not named in the config'}</dd>
            <dt>Platform</dt>
            <dd>{[preview.platform, preview.osVersion].filter(Boolean).join(' ') || 'unknown'}</dd>
            <dt>Interfaces</dt>
            <dd>
              {preview.interfaces.length === 0 ? (
                'none found'
              ) : (
                <ul className="paste-card__ifaces">
                  {preview.interfaces.slice(0, SHOWN).map((i) => (
                    <li key={i.name}>
                      <span>{i.name}</span> {i.addresses.join(', ')}
                    </li>
                  ))}
                  {preview.interfaces.length > SHOWN && <li>and {preview.interfaces.length - SHOWN} more</li>}
                </ul>
              )}
            </dd>
            {preview.reading.routes.length > 0 && (
              <>
                <dt>Static routes</dt>
                <dd>
                  <ul className="paste-card__ifaces" data-testid="paste-routes">
                    {preview.reading.routes.slice(0, SHOWN).map((r) => (
                      <li key={`${r.destination} ${r.via}`}>
                        <span>{r.destination}</span> {r.via}
                      </li>
                    ))}
                    {preview.reading.routes.length > SHOWN && <li>and {preview.reading.routes.length - SHOWN} more</li>}
                  </ul>
                </dd>
              </>
            )}
            {preview.reading.counts.length > 0 && (
              <>
                <dt>Rules</dt>
                <dd data-testid="paste-rules">{preview.reading.counts.map((c) => `${c.count} ${c.label}`).join(', ')}</dd>
              </>
            )}
          </dl>

          <p className="paste-card__gate" data-testid="paste-destroyed">
            {total === 0
              ? 'The gate found no credentials to destroy.'
              : `The gate destroyed ${total} ${total === 1 ? 'value' : 'values'} before anything was stored: ${preview.destroyed.map(destroyedText).join(', ')}.`}
          </p>

          {state.kind === 'card' && state.reading != null && (
            <p className="paste-card__note" data-testid="paste-reading">
              {state.reading}
            </p>
          )}

          <fieldset className="paste-card__choice">
            {preview.match !== null && (
              <label className={canAttach ? '' : 'paste-card__off'}>
                <input type="radio" name="paste-choice" checked={choice === 'attach'} disabled={!canAttach} onChange={() => setChoice('attach')} />
                Attach to {preview.match.hostname}
                {preview.match.hasCapture && ' (it already carries a config; a second is not accepted yet)'}
                {preview.match.ambiguous && ' (more than one device has this name; add it, then attach by hand)'}
              </label>
            )}
            {preview.match === null ? (
              <span>It will be added as a new device, with a port for each physical interface, tied to it.</span>
            ) : (
              <label>
                <input type="radio" name="paste-choice" checked={choice === 'add'} onChange={() => setChoice('add')} />
                Add as a new device, with a port for each physical interface
              </label>
            )}
          </fieldset>

          <div className="paste-card__actions">
            <button type="button" onClick={() => onChoose(choice)}>{choice === 'attach' ? 'Attach' : 'Add'}</button>
            <button type="button" onClick={onCancel}>Cancel</button>
          </div>
        </>
      )}
    </div>
  );
}
