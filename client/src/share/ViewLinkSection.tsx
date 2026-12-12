// Share › View link (#50, Sign-offs pick A): a read-only snapshot of this design that someone
// with no account opens. Off until a Steward of the whole organisation allows view links; then
// a Steward of this design's folder makes one at the levels ticked, for 1, 7 or 30 days, sees
// how often each was opened, and can end any of them.

import { useCallback, useEffect, useState } from 'react';

import { describeError } from '../api/invitations';
import {
  endViewLink,
  fetchDesignViewLinks,
  makeViewLink,
  viewLinkShows,
  type MadeViewLink,
  type ViewLink,
  type ViewLinkList,
} from '../api/viewLinks';
import { viewDate } from '../components/viewLink/ViewLinkPage';

export const VIEW_LINK_DAYS = [1, 7, 30] as const;

/** One link in a sentence: `Layout only · made by Jo Kim · opened 3 times · ends 18 Dec`. */
export function viewLinkSummary(link: ViewLink): string {
  const opened = link.opens === 0 ? 'not opened yet' : link.opens === 1 ? 'opened once' : `opened ${link.opens} times`;
  const end = link.endedAt != null ? `ended ${viewDate(link.endedAt)}` : link.live ? `ends ${viewDate(link.expiresAt)}` : 'stopped';
  return `${viewLinkShows(link)} · made by ${link.madeByName || 'someone'} · ${opened} · ${end}`;
}

export function ViewLinkSection({
  organisationId,
  designId,
  origin = typeof window === 'undefined' ? '' : window.location.origin,
}: {
  organisationId: string;
  designId: string;
  origin?: string;
}) {
  const [list, setList] = useState<ViewLinkList | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [mode, setMode] = useState<'list' | 'form' | MadeViewLink>('list');
  const [addresses, setAddresses] = useState(false);
  const [notes, setNotes] = useState(false);
  const [days, setDays] = useState(7);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);

  const load = useCallback(async () => {
    try {
      setList(await fetchDesignViewLinks(organisationId, designId));
    } catch (e) {
      setProblem(describeError(e));
    }
  }, [organisationId, designId]);

  useEffect(() => {
    void load();
  }, [load]);

  async function make() {
    setBusy(true);
    setProblem(null);
    try {
      const made = await makeViewLink(organisationId, designId, { days, addresses, notes });
      setMode(made);
      setCopied(false);
      await load();
    } catch (e) {
      setProblem(describeError(e));
    }
    setBusy(false);
  }

  async function end(link: ViewLink) {
    setBusy(true);
    setProblem(null);
    try {
      await endViewLink(organisationId, link.id);
      await load();
    } catch (e) {
      setProblem(describeError(e));
    }
    setBusy(false);
  }

  const live = list?.links.filter((l) => l.live) ?? [];
  return (
    <section className="share-panel__view" data-testid="share-view-link">
      <div className="share-panel__section-head">View link</div>
      {list == null && problem == null && <p className="share-panel__note">Loading…</p>}
      {list != null && !list.allowed && (
        <p className="share-panel__note" data-testid="share-view-link-off">
          View links are off in this organisation. A Steward of the whole organisation can allow them in Steward › View links.
        </p>
      )}
      {list != null && list.allowed && mode === 'list' && (
        <>
          <p className="share-panel__note">
            Anyone with a view link sees this design as it was when the link was made, without signing in. Later changes don&rsquo;t reach
            it, and the vault and saved passwords never do.
          </p>
          {live.length > 0 && (
            <ul className="share-panel__links" data-testid="share-view-links">
              {live.map((link) => (
                <li key={link.id}>
                  <span>{viewLinkSummary(link)}</span>
                  <button type="button" className="org-btn" disabled={busy} onClick={() => void end(link)}>
                    End
                  </button>
                </li>
              ))}
            </ul>
          )}
          <button type="button" className="share-panel__invite" data-testid="share-view-link-make" onClick={() => setMode('form')}>
            Make a view link
          </button>
        </>
      )}
      {list != null && list.allowed && mode === 'form' && (
        <form
          className="org-form"
          data-testid="share-view-link-form"
          onSubmit={(e) => {
            e.preventDefault();
            void make();
          }}
        >
          <div className="org-form__title">Make a view link</div>
          <fieldset className="org-field org-field--set">
            <legend className="org-field__label">What it shows</legend>
            <label className="org-radio">
              <input type="checkbox" checked disabled />
              <span>
                <strong>Layout</strong>
                <span className="org-field__hint"> Places, racks, devices, ports and cables. Always.</span>
              </span>
            </label>
            <label className="org-radio">
              <input type="checkbox" checked={addresses} onChange={(e) => setAddresses(e.target.checked)} />
              <span>
                <strong>Addresses</strong>
                <span className="org-field__hint">
                  {' '}
                  IP addresses, VLANs and interface descriptions. Descriptions are typed text too, so read them first.
                </span>
              </span>
            </label>
            <label className="org-radio">
              <input type="checkbox" checked={notes} onChange={(e) => setNotes(e.target.checked)} />
              <span>
                <strong>Notes</strong>
                <span className="org-field__hint">
                  {' '}
                  Shared notes, and the labels on cables and lines. Fathom leaves out passwords it recognises, but it can&rsquo;t spot every
                  one typed into a note, so read them first.
                </span>
              </span>
            </label>
          </fieldset>
          <fieldset className="org-field org-field--set">
            <legend className="org-field__label">It stops working after</legend>
            {VIEW_LINK_DAYS.map((d) => (
              <label key={d} className="org-radio">
                <input type="radio" name="view-link-days" checked={days === d} onChange={() => setDays(d)} />
                <span>
                  <strong>{d === 1 ? '1 day' : `${d} days`}</strong>
                </span>
              </label>
            ))}
          </fieldset>
          <p className="org-note">
            The vault, saved passwords, serial numbers, history and who changed what are never in it. Every time it is opened goes on
            the organisation&rsquo;s history, and you can end it any time.
          </p>
          <div className="org-actions">
            <button type="submit" className="org-btn btn-main" disabled={busy}>
              {busy ? 'Making…' : 'Make the link'}
            </button>
            <button type="button" className="org-btn" onClick={() => setMode('list')} disabled={busy}>
              Cancel
            </button>
          </div>
        </form>
      )}
      {typeof mode === 'object' && (
        <div className="org-form" data-testid="share-view-link-made">
          <div className="org-form__title">Send this link</div>
          <div className="org-field">
            <span className="org-field__label">Link</span>
            <code className="org-code" data-testid="share-view-link-address">
              {origin}
              {mode.path}
            </code>
            <button
              type="button"
              className="org-btn"
              onClick={() => {
                void navigator.clipboard
                  ?.writeText(`${origin}${mode.path}`)
                  .then(() => setCopied(true))
                  .catch(() => setCopied(false));
              }}
            >
              {copied ? 'Copied.' : 'Copy the link'}
            </button>
          </div>
          <p className="org-note">
            <strong>This is the only time Fathom shows it.</strong> {viewLinkShows(mode.link)}. Anyone who has it can open the snapshot until{' '}
            {viewDate(mode.link.expiresAt)}, unless you end it here first.
          </p>
          <div className="org-actions">
            <button type="button" className="org-btn btn-main" onClick={() => setMode('list')}>
              Done
            </button>
          </div>
        </div>
      )}
      {problem != null && (
        <p className="share-panel__problem" role="alert">
          {problem}
        </p>
      )}
    </section>
  );
}
