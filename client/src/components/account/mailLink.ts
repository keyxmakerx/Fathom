import { useEffect, useState } from 'react';

// The links Fathom's mail carries (ADR-0106): `#work` opens the Work tab, `#account` and
// `#account-mail` open Your account (at Mail), and `#mail-confirm=<64 hex>` opens Mail and uses
// the token. Read once at load and cleared from the address bar, like a reset link.

export type MailLink = { kind: 'work' } | { kind: 'account'; mail: boolean } | { kind: 'confirm'; token: string };

const CONFIRM = /^#mail-confirm=([0-9a-f]{64})$/;

export function readMailLink(hash: string): MailLink | null {
  const h = hash.trim();
  if (h === '#work') return { kind: 'work' };
  if (h === '#account') return { kind: 'account', mail: false };
  if (h === '#account-mail') return { kind: 'account', mail: true };
  const m = CONFIRM.exec(h);
  return m ? { kind: 'confirm', token: m[1]! } : null;
}

/**
 * The mail link the page was opened with, for the first session signed in after it (a later
 * sign-in, perhaps somebody else's, does not get it). The address bar is cleared at once, so a
 * confirmation token goes no further than this read.
 */
export function useMailLink(sessionId: string | null): MailLink | null {
  const [link] = useState(() => (typeof window === 'undefined' ? null : readMailLink(window.location.hash ?? '')));
  const [forSession, setForSession] = useState<string | null>(null);
  useEffect(() => {
    if (link !== null) window.history.replaceState(null, '', window.location.pathname);
  }, [link]);
  useEffect(() => {
    if (link !== null && sessionId !== null && forSession === null) setForSession(sessionId);
  }, [link, sessionId, forSession]);
  return link !== null && sessionId !== null && sessionId === forSession ? link : null;
}
