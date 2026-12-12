// The page someone with a view link sees (#50, Sign-offs pick A): `/view#vl_…`, no account, no
// sign-in. It opens the link once, draws the snapshot on the ordinary canvas with nothing to
// edit, and says plainly what it is: a snapshot, from when, until when, and at which levels.
// No third-party resource is fetched and the page asks for no referrer, so the link in the
// address bar goes nowhere else (W3C TAG, "Good Practices for Capability URLs", 2014). Once read,
// the link's secret leaves the address bar and the browser's history.

import { useEffect, useMemo, useState } from 'react';

import { ApiRefusal } from '../../api/errors';
import { openViewLink, viewLinkShows, viewTokenFromLocation, type OpenedViewLink } from '../../api/viewLinks';
import { readPlain } from '../../document/plain';
import { viewOf } from '../../document/view';
import type { Document } from '../../document/model';
import { Drawing } from '../drawing/Drawing';
import type { Selection } from '../drawing/contract';
import { SkeletonRacks } from '../ui/Skeleton';
import './viewLink.css';

const NOTHING = () => {};

/** `14 Dec 2026` in the reader's own locale and time zone. */
export function viewDate(unix: number): string {
  return new Date(unix * 1000).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
}

/** The line under the name: what this is, from when, until when. */
export function viewLinkLine(opened: Pick<OpenedViewLink, 'madeAt' | 'expiresAt' | 'addresses' | 'notes'>): string {
  return `A view-only snapshot from ${viewDate(opened.madeAt)}. ${viewLinkShows(opened)}. The link stops working on ${viewDate(opened.expiresAt)}.`;
}

type State =
  | { kind: 'opening' }
  | { kind: 'open'; opened: OpenedViewLink; doc: Document }
  | { kind: 'refused'; words: string };

export function isViewPath(pathname: string): boolean {
  return pathname.replace(/\/+$/, '') === '/view';
}

export function ViewLinkPage({ location = window.location }: { location?: { pathname: string; hash: string } }) {
  const [token] = useState(() => viewTokenFromLocation(location));
  const [state, setState] = useState<State>(() =>
    token == null
      ? { kind: 'refused', words: 'This address is not a whole view link. Open the link you were sent again, or ask whoever sent it for it.' }
      : { kind: 'opening' },
  );

  useEffect(() => {
    // Read once, then out of the address bar and the browser's history: the link is the key to
    // the snapshot, and history is where a shared computer keeps it.
    if (token != null && location === window.location) window.history.replaceState(null, '', location.pathname);
  }, [token, location]);
  const [selected, setSelected] = useState<Selection | null>(null);
  const [zoom, setZoom] = useState(100);

  useEffect(() => {
    // Nothing this page fetches needs to know where it came from.
    const meta = document.createElement('meta');
    meta.name = 'referrer';
    meta.content = 'no-referrer';
    document.head.appendChild(meta);
    document.title = 'Fathom view link';
    return () => meta.remove();
  }, []);

  useEffect(() => {
    if (token == null) return;
    let cancelled = false;
    openViewLink(token)
      .then((opened) => {
        const doc = readPlain(new TextEncoder().encode(opened.design));
        if (!cancelled) setState({ kind: 'open', opened, doc });
        if (opened.name) document.title = `${opened.name} · Fathom view link`;
      })
      .catch((e: unknown) => {
        if (cancelled) return;
        const words =
          e instanceof ApiRefusal
            ? e.retryAfterSeconds != null
              ? `${e.message} Try again in ${Math.ceil(e.retryAfterSeconds / 60)} minutes.`
              : e.message
            : 'This link could not be opened. Check your connection and try again.';
        setState({ kind: 'refused', words });
      });
    return () => {
      cancelled = true;
    };
  }, [token]);

  const view = useMemo(() => (state.kind === 'open' ? viewOf(state.doc, state.opened.models) : null), [state]);

  return (
    <div className="view-link" data-testid="view-link-page">
      <header className="view-link__bar">
        <span className="view-link__brand">Fathom</span>
        {state.kind === 'open' ? (
          <div className="view-link__about">
            <h1 className="view-link__name" data-testid="view-link-name">
              {state.opened.name ?? 'Untitled design'}
            </h1>
            <p className="view-link__line" data-testid="view-link-line">
              {viewLinkLine(state.opened)}
              {state.opened.withheld > 0
                ? ` ${state.opened.withheld === 1 ? 'One field was' : `${state.opened.withheld} fields were`} left out because ${state.opened.withheld === 1 ? 'it' : 'they'} looked like a password.`
                : ''}
            </p>
          </div>
        ) : null}
        <span className="view-link__badge">View only</span>
      </header>
      <main className="view-link__canvas">
        {state.kind === 'opening' ? <SkeletonRacks label="Opening the view link…" /> : null}
        {state.kind === 'refused' ? (
          <div className="view-link__refused" role="alert" data-testid="view-link-refused">
            <p>{state.words}</p>
            <p className="view-link__muted">A view link is a snapshot a Fathom organisation shared. It can end early, and it always ends after at most 30 days.</p>
          </div>
        ) : null}
        {state.kind === 'open' && view != null ? (
          <Drawing
            view={view}
            selected={selected}
            onSelect={setSelected}
            zoom={zoom}
            onZoomChange={setZoom}
            canDraw={false}
            onPlace={NOTHING}
            onMove={NOTHING}
            fitWholeOnOpen
          />
        ) : null}
      </main>
    </div>
  );
}
