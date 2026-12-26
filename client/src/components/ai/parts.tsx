// Pieces the AI screens share (ADR-0072): what a connection may see, which folders, how
// long, and the plain-words box. Each one is the same on the "Connect an AI app" page, on
// Steward › AI and on a key's own page, so a person reads one vocabulary everywhere.

import { useState, type ReactNode } from 'react';

import { ApiRefusal } from '../../api/errors';
import { KEY_DAYS, TIERS, type Tier } from '../../api/ai';
import type { Scope } from '../../api/scopes';
import './ai.css';

export const TIER_WORDS: Record<Tier, string> = {
  layout: 'Devices, ports, cables, racks, places, tags and spares on hand (never a serial number)',
  addresses: 'Addresses, VLANs and what pasted configs set',
  notes: "Notes and documents, and a spare's custom fields such as its price and supplier",
};

/** What each tick opens to the AI app, in the words `whoami` gives it (MOD-1, sign-off r-model-gaps): the server's
 * `ai_reading::tier_opens` says the same, so a person and their AI read one list. */
export const TIER_OPENS: Record<Tier, string> = {
  layout: "Places, racks, devices with their cards, power supplies and optics, ports, cables, containers, load balancers' virtual servers and pools, plans, issues and spares.",
  addresses: 'VLANs and VLAN membership, interface addresses, management addresses, virtual and pool member addresses, VPNs such as NetBird or Tailscale, and the IP plan.',
  notes: "Shared notes and labels, notes on ports, cables and VPNs, what a plan's steps say, and a spare's price and supplier.",
};

/** What no tick opens, and why (MOD-2): an AI that cannot see these is told they are kept from it on purpose. */
export const KEPT_FROM_AI_WORDS =
  'Never at any level: firewall policy, NAT and IPsec, captured device output, attached files, system settings, passwords and serial numbers.';

export const DAY_WORDS: Record<number, string> = { 30: '30 days', 90: '90 days', 365: '1 year' };

/** The server's own sentence for an AI refusal, which is written to be read. */
export function aiError(e: unknown): string {
  if (e instanceof ApiRefusal) {
    const text = e.message.trim();
    if (text !== '' && text !== 'refused') return text.charAt(0).toUpperCase() + text.slice(1);
    if (e.status === 401) return 'Your sign-in has ended. Sign in again.';
    // The server keeps a fault's cause to its log, so say where to look, not "refused".
    if (e.status >= 500) {
      return "Fathom's server hit a fault and changed nothing. Whoever runs Fathom will find why in the server's log at this time.";
    }
    return 'Fathom refused that.';
  }
  return e instanceof Error ? e.message : 'Something went wrong.';
}

export function Ticks({
  sees,
  ceiling,
  onChange,
  disabled,
}: {
  sees: Tier[];
  /** What the organisation allows at most; the rest show, unticked and off. */
  ceiling: Tier[];
  onChange: (next: Tier[]) => void;
  disabled?: boolean;
}) {
  return (
    <div className="ai-ticks">
      {TIERS.map((tier) => {
        const allowed = tier === 'layout' || ceiling.includes(tier);
        return (
          <label key={tier} className={allowed ? 'ai-tick' : 'ai-tick ai-tick--off'}>
            <input
              type="checkbox"
              checked={sees.includes(tier)}
              disabled={disabled || tier === 'layout' || !allowed}
              onChange={(e) => onChange(e.target.checked ? [...sees, tier] : sees.filter((t) => t !== tier))}
            />
            <span>
              {TIER_WORDS[tier]}
              {!allowed && <span className="ai-tick__why"> · not allowed in this organisation</span>}
              <span className="ai-tick__opens">{TIER_OPENS[tier]}</span>
            </span>
          </label>
        );
      })}
      <p className="ai-ticks__kept">{KEPT_FROM_AI_WORDS}</p>
    </div>
  );
}

export function DayChoice({ days, maxDays, onChange }: { days: number; maxDays: number; onChange: (d: number) => void }) {
  return (
    <div className="ai-seg" role="radiogroup" aria-label="Stops working after">
      {KEY_DAYS.map((d) => (
        <button
          key={d}
          type="button"
          role="radio"
          aria-checked={d === days}
          disabled={d > maxDays}
          className={d === days ? 'ai-seg__item ai-seg__item--on' : 'ai-seg__item'}
          onClick={() => onChange(d)}
        >
          {DAY_WORDS[d]}
        </button>
      ))}
    </div>
  );
}

/** Folder chips: none chosen means every folder the person can read. */
export function FolderChips({
  chosen,
  folders,
  onChange,
  everyLabel = 'Every folder you can read',
}: {
  chosen: string[];
  folders: Scope[];
  onChange?: (next: string[]) => void;
  everyLabel?: string;
}) {
  const [adding, setAdding] = useState(false);
  const name = (id: string) => folders.find((f) => f.scopeId === id)?.displayName ?? 'A folder';
  const left = folders.filter((f) => !chosen.includes(f.scopeId));
  return (
    <div className="ai-chips">
      {chosen.length === 0 && <span className="ai-chip ai-chip--plain">{everyLabel}</span>}
      {chosen.map((id) => (
        <span key={id} className="ai-chip">
          {name(id)}
          {onChange && (
            <button type="button" className="ai-chip__x" aria-label={`Remove ${name(id)}`} onClick={() => onChange(chosen.filter((c) => c !== id))}>
              ×
            </button>
          )}
        </span>
      ))}
      {onChange && left.length > 0 && !adding && (
        <button type="button" className="ai-chip ai-chip--add" onClick={() => setAdding(true)}>
          + Folder
        </button>
      )}
      {onChange && adding && (
        <select
          className="ai-select"
          autoFocus
          defaultValue=""
          aria-label="Add a folder"
          onBlur={() => setAdding(false)}
          onChange={(e) => {
            if (e.target.value) onChange([...chosen, e.target.value]);
            setAdding(false);
          }}
        >
          <option value="" disabled>
            Choose a folder
          </option>
          {left.map((f) => (
            <option key={f.scopeId} value={f.scopeId}>
              {f.path || f.displayName}
            </option>
          ))}
        </select>
      )}
    </div>
  );
}

export function PlainWords({ lines }: { lines: string[] }) {
  return (
    <div className="ai-plain" data-testid="ai-plain-words">
      <div className="ai-plain__title">In plain words</div>
      <ul>
        {lines.map((l) => (
          <li key={l}>{l}</li>
        ))}
      </ul>
    </div>
  );
}

/**
 * The "i" the owner asked for (sign-off r31 ai-reach, "a well made i that is easy to
 * understand"): a small round button beside a heading that opens a short explanation in
 * place, and closes again. Nothing hides behind a hover.
 */
export function Info({ label, children }: { label: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        type="button"
        className={open ? 'ai-info__i ai-info__i--on' : 'ai-info__i'}
        aria-expanded={open}
        aria-label={open ? `Close: ${label}` : label}
        title={label}
        onClick={() => setOpen(!open)}
      >
        i
      </button>
      {open && (
        <span className="ai-info__body" role="note">
          {children}
        </span>
      )}
    </>
  );
}

export function until(unix: number, now = Date.now() / 1000): string {
  const days = Math.ceil((unix - now) / 86400);
  if (days <= 0) return 'ended';
  return days === 1 ? 'in 1 day' : `in ${days} days`;
}


/** One line of a before-and-after list: a field, what it held, what it will hold. `before` null: nothing was there (an add);
 * `after` null: it goes (a release). `note` sits after the value, for a value held back. */
export interface DiffLine {
  key: string;
  label: string;
  before: string | null;
  after: string | null;
  /** Shown in place of the new value, when the value is not shown. */
  held?: string;
}

/** The old value struck through and the new one in the plan colour, one field a line. Shared by the IP plan idea cards
 * and the list of what an AI design idea changes, so a person reads one pattern in both (sign-off ai-ip-plan, look A). */
export function DiffRows({ rows, testId }: { rows: readonly DiffLine[]; testId?: string }) {
  if (rows.length === 0) return null;
  return (
    <dl className="ai-diff" data-testid={testId}>
      {rows.map((r) => (
        <div key={r.key} className="ai-diff__row">
          <dt>{r.label}</dt>
          <dd>
            {r.before !== null && <span className="ai-diff__old">{r.before || '(empty)'}</span>}
            {r.before !== null && r.after !== null && (
              <>
                <span aria-hidden="true"> → </span>
                <span className="sr-only"> becomes </span>
              </>
            )}
            {r.after !== null &&
              (r.held !== undefined ? (
                <span className="ai-diff__held">{r.held}</span>
              ) : (
                <span className="ai-diff__new">{r.after || '(cleared)'}</span>
              ))}
          </dd>
        </div>
      ))}
    </dl>
  );
}
