// Steward › View links (#50, Sign-offs pick A), for a Steward of the whole organisation: the
// switch that allows view links here (off until someone turns it on), and every link made, with
// who made it, what it shows, how often it was opened and when it stops. Links are made from a
// design's Share panel; any of them can be ended here.

import { useCallback, useEffect, useState } from 'react';

import { describeError } from '../../api/invitations';
import { endViewLink, fetchOrganisationViewLinks, setViewLinksAllowed, viewLinkShows, type ViewLink, type ViewLinkList } from '../../api/viewLinks';
import { viewDate } from '../viewLink/ViewLinkPage';

/** Where a link stands, in a word or two. */
export function viewLinkState(link: ViewLink): string {
  if (link.endedAt != null) return `Ended ${viewDate(link.endedAt)}${link.endedByName ? ` by ${link.endedByName}` : ''}`;
  if (link.live) return `Until ${viewDate(link.expiresAt)}`;
  return link.expiresAt * 1000 < Date.now() ? `Expired ${viewDate(link.expiresAt)}` : 'Stopped when links were turned off';
}

export function ViewLinksView({
  data,
  organisationName,
  busy,
  onAllow,
  onEnd,
}: {
  data: ViewLinkList;
  organisationName: string;
  busy: boolean;
  onAllow: (allowed: boolean) => void;
  onEnd: (link: ViewLink) => void;
}) {
  const live = data.links.filter((l) => l.live).length;
  return (
    <section className="org-page" data-testid="steward-view-links">
      <div className="org-page__title">View links</div>
      <p className="org-field__hint">
        A view link lets someone without an account see one design, as it was when the link was made. Stewards make them from a
        design&rsquo;s Share panel. They show layout, and addresses or notes only when ticked; never the vault, saved passwords, serial
        numbers or history, and a password typed into a note is left out when Fathom recognises it. Each lasts 7 days unless its maker chooses 1 or 30, and every open goes on the organisation&rsquo;s
        history.
      </p>
      <label className="org-radio" data-testid="view-links-switch">
        <input type="checkbox" checked={data.allowed} disabled={busy} onChange={(e) => onAllow(e.target.checked)} />
        <span>
          <strong>Allow view links in {organisationName}</strong>
          <span className="org-field__hint">
            {' '}
            {data.allowed
              ? 'Turning this off stops every link at once, and turning it on again does not bring them back.'
              : 'Off: nobody can make a view link, and no link made before opens.'}
          </span>
        </span>
      </label>
      <div className="org-field__label">
        {data.links.length === 0 ? 'No view links yet' : `${live} open now, ${data.links.length} in all`}
      </div>
      {data.links.length > 0 && (
        <table className="org-table" data-testid="view-links-table">
          <thead>
            <tr>
              <th>Design</th>
              <th>Shows</th>
              <th>Made by</th>
              <th>Opened</th>
              <th>Stands</th>
              <th aria-label="End" />
            </tr>
          </thead>
          <tbody>
            {data.links.map((link) => (
              <tr key={link.id}>
                <td>{link.designName ?? 'Untitled design'}</td>
                <td>{viewLinkShows(link)}</td>
                <td>
                  {link.madeByName || 'Someone'}, {viewDate(link.madeAt)}
                </td>
                <td>
                  {link.opens === 0 ? 'Not yet' : link.opens === 1 ? 'Once' : `${link.opens} times`}
                  {link.lastOpenedAt != null ? `, last ${viewDate(link.lastOpenedAt)}` : ''}
                </td>
                <td>{viewLinkState(link)}</td>
                <td>
                  {link.live && (
                    <button type="button" className="org-btn" disabled={busy} onClick={() => onEnd(link)}>
                      End
                    </button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}

export function ViewLinksPage({ organisationId, organisationName }: { organisationId: string; organisationName: string }) {
  const [data, setData] = useState<ViewLinkList | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      setData(await fetchOrganisationViewLinks(organisationId));
    } catch (e) {
      setProblem(describeError(e));
    }
  }, [organisationId]);

  useEffect(() => {
    void load();
  }, [load]);

  async function act(f: () => Promise<unknown>) {
    setBusy(true);
    setProblem(null);
    try {
      await f();
    } catch (e) {
      setProblem(describeError(e));
    }
    await load();
    setBusy(false);
  }

  return (
    <>
      {data == null && problem == null && <p className="home__muted">Loading…</p>}
      {data != null && (
        <ViewLinksView
          data={data}
          organisationName={organisationName}
          busy={busy}
          onAllow={(allowed) => {
            // Ticked at once; the list reloads from the server after, and a refusal puts it back.
            setData({ ...data, allowed });
            void act(() => setViewLinksAllowed(organisationId, allowed));
          }}
          onEnd={(link) => void act(() => endViewLink(organisationId, link.id))}
        />
      )}
      {problem != null && (
        <p className="home__error" role="alert">
          {problem}
        </p>
      )}
    </>
  );
}
