import { Fragment, lazy, Suspense, useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { FormEvent } from 'react';

import { beginSignIn, completeSignIn, isSecondFactorNeeded, signOut, type SignInChallenge } from './api/auth';
import { identityOfSlot, PRINCIPAL_KIND_OPERATOR } from './api/constants';
import { appCodeEnrolmentRequired, fetchOwnName } from './api/credentials';
import { ApiRefusal } from './api/errors';
import { makePracticeSpace } from './components/home/practiceSpace';
import { FIRST_SAMPLE_WORDS, type PracticeMade } from './components/home/PracticeWelcome';
import { describeOwnNetworkFailure, makeOwnNetwork, OwnNetworkFailure, type OwnNetworkProgress, type PreparedOwnNetwork } from './components/home/ownNetwork';
import {
  beginOperatorBootstrap,
  completeOperatorBootstrap,
  useConsoleHost,
  type OperatorBootstrapChallenge,
} from './api/placement';
import { useSetupState } from './api/setup';
import type { OrganisationClaim } from './api/console';
import { designTitle, fetchDesigns, renameDesign, sortDesignsByRecency, type DesignSummary } from './api/designs';
import { fetchOrganisations, type Organisation } from './api/organisations';
import { scanFromLocation, type ScanTarget } from './components/phone/scan';
import { OPEN_ELSEWHERE_EVENT } from './api/estate';
import { isPhoneNow, useTablet } from './components/phone/usePhone';
import { PhoneHomeScan } from './components/phone/PhoneHomeScan';
import { buildScopeForest, fetchScopes, pathTo, type Scope, type ScopeTreeNode } from './api/scopes';
import { openDesign } from './api/payload';
import { readPlain } from './document/plain';
import { isNodeOfKind } from './document/model';
import { doorScan, doorScanNotice } from './components/places/doorScan';
import { TermixOrganisation } from './components/termix/useTermix';
import { TypeItYourself } from './components/typing/typeItYourself';
import { Enrol, invitationFromLocation } from './components/Enrol';
import { FirstRun, setupCodeFromLocation } from './components/FirstRun';
import { InviteWhileSignedIn } from './components/InviteWhileSignedIn';
import { Reset, tokenFromLocation } from './components/Reset';
import { useMailLink } from './components/account/mailLink';
import type { HomeTab } from './components/home';
import { initialPageLink } from './components/home/pageLink';
import { homeOrganisationKey } from './components/home/organisationKey';
import { writePref } from './prefs';
import { askToOpenPurchase, askToStartOrder } from './components/purchases/placeRequest';

/** The Home tab the address asks for (`#admin/…`, `#steward/…`, `#purchases/…`; r71), else Designs. */
function tabFromLink(): HomeTab {
  const link = initialPageLink();
  return link?.tab === 'admin' ? 'admin' : link?.tab === 'steward' ? 'organisation' : link?.tab === 'purchases' ? 'purchases' : 'designs';
}
import type { DirectEntry } from './components/home';
import { Shell } from './components/Shell';
import type { Lens, Place, ShellProps } from './components/Shell';
import { saveLook } from './components/drawing/look';
import { loadResume } from './components/design/resume';
import { saveSheet } from './components/inventory/sheetPref';
import { canDrawFor } from './components/design/useDesignSession';
import { LENSES_IN } from './components/shell/lens';
import { PopoverRow, usePopoverClose } from './components/shell/Popover';
import type { PathPart } from './components/shell/types';
import { SignIn } from './components/SignIn';
import { generateKeyPair, listKeySlots } from './crypto/keys';
import { ownInitials, useOwnInitials } from './ownName';
import { installExpiryTimers } from './state/expiryTimers';
import { takeSignedOutNotice } from './state/signedOutNotice';
import { ACCOUNT_PLANE, getSession, getSessionOn, OPERATOR_PLANE, setPlane, setSession, subscribe, type ActiveSession } from './state/sessionState';
import { claimThisTab, loadAccountSession, sweepStaleTabSessions } from './state/tabSessions';
import { usePlaceHistory } from './state/whereHistory';

// Split from the first screen: sign-in, enrolment and the Home list load at once; the design
// canvas (React Flow and the engine's callers), the Admin console, Account settings, the AI
// connect page and the claim flow each arrive as their own file when first opened.
const Account = lazy(() => import('./components/Account').then((m) => ({ default: m.Account })));
const ConnectAiApp = lazy(() => import('./components/ai/ConnectAiApp').then((m) => ({ default: m.ConnectAiApp })));
const ClaimOrganisation = lazy(() => import('./components/claim').then((m) => ({ default: m.ClaimOrganisation })));
const Home = lazy(() => import('./components/home').then((m) => ({ default: m.Home })));
const Console = lazy(() => import('./components/console/Console').then((m) => ({ default: m.Console })));
const DesignPlace = lazy(() => import('./components/design/DesignPlace').then((m) => ({ default: m.DesignPlace })));

/** What shows while one of those files is on its way. */
function Arriving({ children }: { children: React.ReactNode }) {
  return (
    <Suspense fallback={<p role="status" className="arriving">Loading…</p>}>{children}</Suspense>
  );
}

/**
 * Which door an unsigned-in visitor is at. Three since ADR-0056 decision 1
 * took the setup door away: `sign-in` takes an address and a password, and a
 * verification code when the server asks for one; `enrol` redeems an
 * invitation, which is still the key path and unchanged; `reset` is "forgot
 * my password" and the screen its link lands on. The first operator's setup
 * is no longer a door at all — the server says whether this deployment has
 * been set up, and while it has not, the first-run flow is the only screen
 * there is. Nobody self-registers (`docs/OPEN-QUESTIONS.md` B5), so no door
 * creates an account.
 */
type Door = 'sign-in' | 'enrol' | 'reset';

/**
 * Where a signed-in person is.
 *
 * **Home is not a place** — ADR-0047 §1 names exactly two, Racks and
 * Inventory, and Home is what you land on. That is why `Shell` is given
 * `place: null` here rather than a third value: on Home neither word in the
 * bar is marked, and the lens row and zoom are absent because Home is not
 * the camera.
 */
type View =
  | { kind: 'home' }
  | { kind: 'place'; place: Place; organisation: Organisation; design: DesignSummary; openDevice?: string };

/**
 * An operator sign-in `enterConsole` is waiting on a verification code for
 * (ADR-0057 decision 2): which of the two ways in it was on, and the
 * unspent challenge to retry with.
 */
type OperatorSignInPending =
  | { kind: 'existing'; challenge: SignInChallenge }
  | { kind: 'bootstrap'; accountSession: ActiveSession; bootstrap: OperatorBootstrapChallenge };

/** Under Admin's code field: where the code comes from, and why it is asked for. */
const ADMIN_CODE_HINT = 'Six digits from your authenticator app. Admin asks for them before it opens.';
/** The same prompt when it comes from making a network or the practice space, which Fathom carries on with itself. */
const MAKE_CODE_HINT =
  'Six digits from your authenticator app. Making your own space is an Admin step, so Fathom asks once and then carries on.';

/** ADR-0057 decision 2's step-up code prompt, drawn in Home's Admin tab
 * (ADR-0060 decision 7). Outside a popover `usePopoverClose` closes nothing,
 * so it stays put for a retry after a wrong code. */
function AdminCodePromptForm({
  enteringConsole,
  operatorCode,
  onCodeChange,
  onSubmit,
  hint = ADMIN_CODE_HINT,
  submitLabel = 'Continue',
}: {
  enteringConsole: boolean;
  operatorCode: string;
  onCodeChange: (value: string) => void;
  onSubmit: (event: FormEvent<HTMLFormElement>, close: () => void) => void;
  hint?: string;
  submitLabel?: string;
}) {
  const close = usePopoverClose();
  return (
    <form
      className="admin-code"
      data-testid="console-code-prompt"
      onSubmit={(event) => onSubmit(event, close)}
    >
      <label className="admin-code__label" htmlFor="console-verification-code">
        Verification code
      </label>
      {/* The input sits alone in its own box, as on the sign-in card:
          Bitwarden reads an input's following siblings as its label. */}
      <div className="admin-code__row">
        <div className="admin-code__control">
          <input
            id="console-verification-code"
            name="totp"
            className="admin-code__input"
            type="text"
            inputMode="numeric"
            autoComplete="one-time-code"
            spellCheck={false}
            aria-describedby="console-verification-code-hint"
            value={operatorCode}
            onChange={(event) => onCodeChange(event.target.value)}
            disabled={enteringConsole}
            required
          />
        </div>
        <button
          type="submit"
          className="btn btn-main"
          disabled={enteringConsole || operatorCode.trim().length === 0}
        >
          {enteringConsole ? 'Checking…' : submitLabel}
        </button>
      </div>
      {/* Says where the code comes from. Outside the input's box, as on the sign-in card. */}
      <p id="console-verification-code-hint" className="admin-code__hint">
        {hint}
      </p>
    </form>
  );
}

export default function App() {
  const session = useSyncExternalStore(subscribe, getSession);
  // UI review r1, H7: the bar's letters come from the account's own name (the server's rule, `initials.ts`), asked
  // of the server once per address and remembered, so Home, Admin and the canvas show one mark.
  const ownAddress = (getSessionOn(ACCOUNT_PLANE) ?? (session?.kind === 'operator' ? null : session))?.address ?? '';
  useOwnInitials(ownAddress, ownAddress !== '' ? fetchOwnName : undefined);

  // ADR-0057 decision 4: restores the account session before first render,
  // so the sign-in door never flashes. Decision 6 excludes Site, which
  // stays signed out on reload; `claimThisTab` refuses a duplicate tab.
  const [restoringSession, setRestoringSession] = useState(true);
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      await sweepStaleTabSessions();
      const { tabId, isCopy } = await claimThisTab();
      if (!isCopy) {
        const stored = await loadAccountSession(tabId);
        if (stored && stored.expiresAtUnix > Date.now() / 1000 && !cancelled) {
          setSession(stored);
        }
      }
      if (!cancelled) setRestoringSession(false);
    })();
    return () => {
      cancelled = true;
    };
  }, []);
  useEffect(() => {
    installExpiryTimers();
  }, []);

  // ADR-0055 client (a): a link carrying a reset token opens the reset
  // screen and nothing else. Read once, before the first render, so the
  // screen does not flash the ordinary door first.
  const [resetToken] = useState<string | null>(() =>
    typeof window === 'undefined' ? null : tokenFromLocation(window.location),
  );
  // ADR-0056 decision 6: an invitation is redeemed at the address it
  // carries, `/invite#inv_…`, and the token is in the fragment so that it
  // never reaches a request line or a log. Read once, before the first
  // render, for the same reason the reset token is.
  const [invitationToken] = useState<string | null>(() =>
    typeof window === 'undefined' ? null : invitationFromLocation(window.location),
  );
  // ADR-0108: a new admin opens the setup code a colleague handed them at `/setup#op_…`. Read
  // once and cleared from the address bar, as the invitation is.
  const [setupCode, setSetupCode] = useState<string | null>(() =>
    typeof window === 'undefined' ? null : setupCodeFromLocation(window.location),
  );
  useEffect(() => {
    if (setupCode !== null && typeof window !== 'undefined' && window.location.pathname.startsWith('/setup')) {
      window.history.replaceState(null, '', '/');
    }
  }, [setupCode]);
  // ADR-0072 decision 15: an AI app sends the person to `/oauth/authorize?…` to sign in
  // and choose what it may read. Read once, before sign-in can change the address; the
  // page shows after sign-in, in place of Home.
  const [connectQuery, setConnectQuery] = useState<string | null>(() =>
    typeof window !== 'undefined' && window.location.pathname === '/oauth/authorize' ? window.location.search : null,
  );
  // ADR-0075: a label's QR opens `/scan#<design>/<node>`. Read once, like the invitation, and the
  // address cleared at once; the item opens after sign-in, in its design, if this account may read it.
  const [pendingScan, setPendingScan] = useState<ScanTarget | null>(() =>
    typeof window === 'undefined' ? null : scanFromLocation(window.location),
  );
  const [scanRequest, setScanRequest] = useState<{ designId: string; nodeId: string; door?: boolean } | null>(null);
  const [scanNotice, setScanNotice] = useState<string | null>(null);
  useEffect(() => {
    if (typeof window !== 'undefined' && scanFromLocation(window.location) !== null) window.history.replaceState(null, '', '/');
  }, []);
  // ADR-0079: a thing found in another design opens the way a scanned label does.
  useEffect(() => {
    if (typeof window === 'undefined') return undefined;
    const onOpen = (event: Event) => {
      const detail = (event as CustomEvent<ScanTarget>).detail;
      if (detail && typeof detail.designId === 'string' && typeof detail.nodeId === 'string') setPendingScan(detail);
    };
    window.addEventListener(OPEN_ELSEWHERE_EVENT, onOpen);
    return () => window.removeEventListener(OPEN_ELSEWHERE_EVENT, onOpen);
  }, []);
  const [door, setDoor] = useState<Door>(
    invitationToken ? 'enrol' : resetToken ? 'reset' : 'sign-in',
  );

  // The fragment is cleared from the address bar as soon as it has been
  // read, so a reload, a bookmark or a pasted URL does not carry a live
  // invitation or reset token any further. `replaceState` leaves no history entry to
  // go back to.
  useEffect(() => {
    if ((invitationToken === null && resetToken === null) || typeof window === 'undefined') return;
    window.history.replaceState(null, '', window.location.pathname);
  }, [invitationToken, resetToken]);
  // An invitation link opened by somebody already signed in (owner,
  // 2026-10-12: "i got lost when i tried to accept her invite"). The enrol
  // door only draws with no session, so without this the link landed on Home
  // saying nothing. `enrolDoorShown` is what tells "was signed in when the
  // link opened" from "has just redeemed it here": the door draws first in the
  // second case, and its own `signIn` is what makes the session.
  const [inviteDismissed, setInviteDismissed] = useState(false);
  const [leavingForInvite, setLeavingForInvite] = useState(false);
  const enrolDoorShown = useRef(false);
  useEffect(() => {
    if (!session && door === 'enrol' && invitationToken !== null) enrolDoorShown.current = true;
  }, [session, door, invitationToken]);
  const [view, setView] = useState<View>({ kind: 'home' });
  const tablet = useTablet();
  // The design last open, so Home and Admin can go straight back to it: the
  // bar's Canvas and Inventory are the way back rather than dead words.
  const [lastPlace, setLastPlace] = useState<Extract<View, { kind: 'place' }> | null>(null);
  useEffect(() => {
    if (view.kind === 'place') setLastPlace(view);
  }, [view]);

  // ADR-0055 client (a): what the sign-in door is told by whatever sent the
  // person back to it — a finished reset, or a first run that set the
  // password and could not sign in with it. (A finished first run lands on
  // Home instead: ADR-0056 decision 2 step 5.)
  const [signInAddress, setSignInAddress] = useState<string | undefined>(undefined);
  const [signInNotice, setSignInNotice] = useState<string | null>(null);

  // ADR-0055 client (a): the setup gate. `null` is "not asked yet"; `true`
  // is the server's own `set up an authenticator first` refusal, which is a
  // route to a screen and not a wall (`api/credentials.ts`, which also
  // matches the sentence a server from before ADR-0056 sends).
  const [appCodeNeeded, setAppCodeNeeded] = useState<boolean | null>(null);

  // ADR-0056 decision 1: the server's one bit about this deployment, asked
  // at boot beside the console-host flag. While it says `pending` the
  // first-run flow is the whole of what this client shows; `done` is the
  // sign-in door; an error is the sign-in door too, logged, because a server
  // that could not answer never said this deployment was unconfigured.
  const setupState = useSetupState();
  useEffect(() => {
    if (setupState.status === 'error') {
      console.error(`GET /setup/state: ${setupState.message}`);
    }
  }, [setupState]);

  // True once the first-run flow has finished, so that the bit above — read
  // once per page load, and still `pending` in this page's memory — does not
  // pull the person back to the start of the flow they have just completed.
  const [firstRunDone, setFirstRunDone] = useState(false);

  // ADR-0055 client (a): the account's own credential screen is open, and
  // the account menu's "Signed-in browsers" opens it at that section.
  const [accountOpen, setAccountOpen] = useState(false);
  const [accountFocus, setAccountFocus] = useState<'browsers' | 'mail' | undefined>(undefined);

  // Home's tab (ADR-0060 decision 7), kept here so leaving Admin by a tab
  // lands on that tab, and the Admin pill can choose Admin.
  // `#admin/…` and `#steward/…` open on that page (r71, pages with their own address).
  const [homeTab, setHomeTab] = useState<HomeTab>(tabFromLink);
  // Joined from an invitation and still waiting for a steward: Home says so, and
  // Admin (tab and pill) goes while it is true.
  const [waitingInvitee, setWaitingInvitee] = useState(false);

  // The organisation claim screen (ADR-0057 decision 5). `token`/`noticeAddress`
  // set: handed over from "Claim it now"; absent: Home's own "Claim an organisation".
  const [claiming, setClaiming] = useState<{ token?: Uint8Array; noticeAddress?: string } | null>(null);

  // Sign-out does not reload the page, so whatever was open belongs to the
  // session that ended: the next sign-in starts on Home.
  const accountSessionId = getSessionOn(ACCOUNT_PLANE)?.sessionId ?? null;
  useEffect(() => {
    setView({ kind: 'home' });
    setLastPlace(null);
    setHomeTab(tabFromLink());
    setAccountOpen(false);
    setClaiming(null);
  }, [accountSessionId]);
  usePlaceHistory({ view, homeTab, accountOpen }, { setView, setHomeTab, setAccountOpen }, accountSessionId);
  // ADR-0106: a link from Fathom's mail opens its page once someone is signed in.
  const mailLink = useMailLink(accountSessionId);
  const [mailToken, setMailToken] = useState<string | undefined>(undefined);
  useEffect(() => {
    if (mailLink?.kind === 'work') setHomeTab('work');
    if (mailLink?.kind === 'account' || mailLink?.kind === 'confirm') {
      setPlane(ACCOUNT_PLANE);
      setAccountFocus(mailLink.kind === 'confirm' || mailLink.mail ? 'mail' : undefined);
      setMailToken(mailLink.kind === 'confirm' ? mailLink.token : undefined);
      setAccountOpen(true);
    }
  }, [mailLink]);

  // ADR-0057 decision 8: a tab whose session died elsewhere finds out here,
  // the next time it notices. A deliberate `signOut` never sets the flag
  // `takeSignedOutNotice` reads, so that path stays silent.
  const previousAccountSessionId = useRef<string | null>(accountSessionId);
  useEffect(() => {
    const had = previousAccountSessionId.current;
    previousAccountSessionId.current = accountSessionId;
    if (had !== null && accountSessionId === null && takeSignedOutNotice()) {
      setSignInAddress(undefined);
      setSignInNotice('You were signed out.');
      setDoor('sign-in');
    }
  }, [accountSessionId]);

  // The app-code gate, asked once per session: an account that holds the
  // operator custody and has no confirmed authenticator gets a session good for
  // `/credentials/*` alone, and the server says so with a typed refusal on
  // the first ordinary route. Asking one route on purpose puts the answer
  // here, where the screen can be chosen, rather than inside whichever
  // surface happened to fetch first.
  const sessionId = session?.sessionId ?? null;
  const sessionKind = session?.kind ?? null;
  const firstRun = setupState.status === 'ready' && setupState.state === 'pending' && !firstRunDone;
  useEffect(() => {
    if (sessionId === null || sessionKind !== 'steward' || firstRun) {
      setAppCodeNeeded(null);
      return;
    }
    let cancelled = false;
    appCodeEnrolmentRequired()
      .then((needed) => {
        if (!cancelled) setAppCodeNeeded(needed);
      })
      .catch(() => {
        if (!cancelled) setAppCodeNeeded(false);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, sessionKind, firstRun]);

  // ---------------------------------------------------------------------
  // ADR-0055 — the console entry (client streams (a) and (b), merged)
  //
  // The one block on the account side that leads to the operator side. It
  // asks the host whether the console lives here (`useConsoleHost()`), and
  // only then offers the Site entry at all. On any other host there is
  // nothing operator-side to hide, because nothing is rendered — decision 9:
  // *absent*, not hidden.
  //
  // **Pressing it is what asks whether this account holds the custody.** No
  // route reports that without acting on it: `POST /admin/operators/self/key`
  // registers the browser's key and answers with the operator id, or refuses.
  // So the entry is offered to a signed-in account on a console host, the
  // press runs `bootstrapOperatorSession`, and a refusal is shown in the
  // server's own words and takes the entry away for the rest of this session
  // rather than inviting a second press that would be refused the same way.
  //
  // **Both sessions stay live** (decision 1: one person, two custodies).
  // `setSession` files the operator session on the operator plane and brings
  // it into view; the account session is untouched on its own plane with its
  // own request counter, so Home is one press away and no sign-in happens in
  // between (`state/sessionState.ts`).
  // ---------------------------------------------------------------------
  const consoleHostState = useConsoleHost();
  const consoleHost = consoleHostState.status === 'ready' && consoleHostState.flag.consoleHost;
  const [enteringConsole, setEnteringConsole] = useState(false);
  const [consoleRefusal, setConsoleRefusal] = useState<string | null>(null);
  const [custodyRefused, setCustodyRefused] = useState(false);
  // ADR-0057 decision 2: the account session endorsing an operator sign-in
  // needs a fresh verification code when its own proof has gone stale. Held
  // here so the inline prompt below can retry with the SAME challenge —
  // `SecondFactorNeeded` is a rollback, and the nonce it left is still good.
  const [operatorCodePending, setOperatorCodePending] = useState<OperatorSignInPending | null>(null);
  // What to carry on with once the code just asked for is accepted (making a network or the practice space), so one
  // press of the code's own button finishes the job instead of sending the person back to press Continue again.
  const resumeAfterCode = useRef<(() => void) | null>(null);
  const [operatorCode, setOperatorCode] = useState('');

  /** Answers 'refused' when the server says this account holds no operator custody (or the host has no console).
   * `quiet` is for a press that only asked on the way to something else (Open sample asking for a Practice space): the
   * refusal is answered, not shown, and Admin stays on offer (ADR-0055 decision 9), as it was before the question. */
  async function enterConsole(close: () => void, { quiet = false }: { quiet?: boolean } = {}): Promise<'refused' | undefined> {
    const accountSession = getSessionOn(ACCOUNT_PLANE);
    if (!accountSession) return;
    // Already picked up in this browser: this is a change of plane, not a
    // second sign-in and not a second key registration.
    if (getSessionOn(OPERATOR_PLANE)) {
      setPlane(OPERATOR_PLANE);
      close();
      return;
    }
    setEnteringConsole(true);
    setConsoleRefusal(null);
    setOperatorCodePending(null);
    resumeAfterCode.current = null;
    try {
      // **A key this browser already holds for an operator is the way in.**
      // The operator plane is still a key sign-in (decision 10's last line),
      // so a second visit signs in with the key the first visit filed and
      // registers nothing: `operator_keys.fpr` is UNIQUE, and a browser that
      // re-registered the same key on every page load would be refused by
      // the database rather than by any rule.
      const existing = await operatorSlotHeldHere();
      if (existing) {
        const challenge = await beginSignIn(existing, PRINCIPAL_KIND_OPERATOR);
        try {
          await completeSignIn(challenge);
          close();
          return;
        } catch (error) {
          if (isSecondFactorNeeded(error)) {
            // The SAME challenge, held: `SecondFactorNeeded` is a rollback
            // and leaves its nonce unspent, so the retry re-posts it rather
            // than asking for another.
            setOperatorCodePending({ kind: 'existing', challenge });
            return;
          }
          // The key this browser holds is not one the server will take —
          // retired, or from an install that has been rebuilt. Fall through
          // and pick the custody up again with a new one.
          console.error(error);
        }
      }
      // **A fresh keypair for the operator custody**, not the account's own.
      // Decision 6: any browser, no pairing; the server takes every live key
      // of the principal (`live_operator_keys`, the lead's resolution 1), so
      // one key per browser per custody is the shape, and reusing the
      // account's would collide with itself the next time this ran.
      const bootstrap = await beginOperatorBootstrap(accountSession, await generateKeyPair());
      try {
        const { session: operatorSession } = await completeOperatorBootstrap(accountSession, bootstrap);
        setSession(operatorSession);
        close();
      } catch (error) {
        if (isSecondFactorNeeded(error)) {
          setOperatorCodePending({ kind: 'bootstrap', accountSession, bootstrap });
          return;
        }
        throw error;
      }
    } catch (error) {
      const noCustody = error instanceof ApiRefusal && (error.status === 403 || error.status === 404);
      if (quiet && noCustody) {
        close();
        return 'refused';
      }
      console.error(error);
      const refusal = error instanceof ApiRefusal ? error.message : null;
      setConsoleRefusal(
        refusal ??
          'This browser could not open the operator console. Nothing was changed on the server.',
      );
      // 403 is the ordinary answer for an account that holds no operator
      // custody, and 404 is a host the console does not answer on. Neither
      // is worth a second press. The refusal shows on Home, behind this
      // popover, so this press closes it like any other.
      close();
      if (noCustody) {
        setCustodyRefused(true);
        return 'refused';
      }
    } finally {
      setEnteringConsole(false);
    }
  }

  /** Retry the pending operator sign-in with the verification code just
   * typed, over the same challenge (ADR-0057 decision 2). */
  async function submitOperatorCode(event: FormEvent<HTMLFormElement>, close: () => void) {
    event.preventDefault();
    if (!operatorCodePending) return;
    setEnteringConsole(true);
    setConsoleRefusal(null);
    try {
      if (operatorCodePending.kind === 'existing') {
        await completeSignIn(operatorCodePending.challenge, { verificationCode: operatorCode });
      } else {
        const { session: operatorSession } = await completeOperatorBootstrap(
          operatorCodePending.accountSession,
          operatorCodePending.bootstrap,
          operatorCode,
        );
        setSession(operatorSession);
      }
      setOperatorCodePending(null);
      setOperatorCode('');
      close();
      const resume = resumeAfterCode.current;
      resumeAfterCode.current = null;
      resume?.();
    } catch (error) {
      console.error(error);
      setConsoleRefusal(error instanceof ApiRefusal ? error.message : 'That code was not accepted.');
      setOperatorCode('');
      // A wrong code spends the challenge's nonce like any refusal, so a
      // retry against it always fails — fetch a fresh one instead. The
      // prompt is about to be redrawn over the same open popover, not
      // closed out from under the person mid-retry.
      try {
        if (operatorCodePending.kind === 'existing') {
          setOperatorCodePending({
            kind: 'existing',
            challenge: await beginSignIn(operatorCodePending.challenge.address, PRINCIPAL_KIND_OPERATOR),
          });
        } else {
          setOperatorCodePending({
            kind: 'bootstrap',
            accountSession: operatorCodePending.accountSession,
            bootstrap: await beginOperatorBootstrap(
              operatorCodePending.accountSession,
              await generateKeyPair(),
            ),
          });
        }
      } catch (refreshError) {
        console.error(refreshError);
        setOperatorCodePending(null);
      }
    } finally {
      setEnteringConsole(false);
    }
  }
  // --- end ADR-0055 console entry --------------------------------------

  // Sign-off r123: "Start your own network". Admin's own act first, like the practice space, so the same code prompt
  // may be asked for; then the claim, the site and an empty design, which opens. A failure part way keeps what was made,
  // and the next press carries on from it.
  const [ownBusy, setOwnBusy] = useState(false);
  const [ownError, setOwnError] = useState<string | null>(null);
  const [ownNotice, setOwnNotice] = useState<string | null>(null);
  const ownProgress = useRef<{ prepared: PreparedOwnNetwork; progress: OwnNetworkProgress } | null>(null);
  const [codeAskedBy, setCodeAskedBy] = useState<'practice' | 'own'>('practice');
  async function makeOwn(name: string, prepared: PreparedOwnNetwork): Promise<boolean> {
    const accountSession = getSessionOn(ACCOUNT_PLANE);
    if (!accountSession) return false;
    setCodeAskedBy('own');
    setOwnBusy(true);
    setOwnError(null);
    setOwnNotice(null);
    try {
      if (!getSessionOn(OPERATOR_PLANE)) {
        await enterConsole(() => {});
        if (!getSessionOn(OPERATOR_PLANE)) {
          setOwnNotice('Type the code above and press Check the code; your network is then made.');
          resumeAfterCode.current = () => void makeOwn(name, prepared);
          return false;
        }
      }
      const from = ownProgress.current?.prepared === prepared ? ownProgress.current.progress : {};
      const made = await makeOwnNetwork(name, prepared, accountSession.address, accountSession.accountId, from);
      ownProgress.current = null;
      const organisation = (await fetchOrganisations()).find((o) => o.organisationId === made.organisationId);
      setPlane(ACCOUNT_PLANE);
      setHomeTab('designs');
      setDirectEntrySession(accountSession.sessionId);
      if (organisation) openIn('racks')(organisation, made.design);
      else setView({ kind: 'home' });
      return true;
    } catch (error) {
      console.error(error);
      setPlane(ACCOUNT_PLANE);
      if (error instanceof OwnNetworkFailure) ownProgress.current = { prepared, progress: error.progress };
      const cause = error instanceof OwnNetworkFailure ? error.cause : error;
      setOwnError(describeOwnNetworkFailure(error, cause instanceof ApiRefusal ? cause.message : null));
      return false;
    } finally {
      setOwnBusy(false);
    }
  }

  // ADR-0069: the practice space. Making it is Admin's own act, so it needs the operator session first; when that
  // waits on a verification code, the prompt shows on the practice card and the next press carries on.
  const [practiceBusy, setPracticeBusy] = useState(false);
  const [practiceError, setPracticeError] = useState<string | null>(null);
  const [practiceJustMade, setPracticeJustMade] = useState<string | null>(null);
  // The server said this account does not run it, so has no Practice space to make; asked once, not at every press.
  const [practiceRefused, setPracticeRefused] = useState(false);
  async function makePractice(): Promise<PracticeMade> {
    const accountSession = getSessionOn(ACCOUNT_PLANE);
    if (!accountSession) return null;
    setCodeAskedBy('practice');
    setPracticeBusy(true);
    setPracticeError(null);
    try {
      if (!getSessionOn(OPERATOR_PLANE)) {
        // Only someone who runs the server can make one (ADR-0069). The server is the one to say so: Home offers the
        // space wherever Admin is offered, and the client cannot tell who runs the server until it asks.
        if ((await enterConsole(() => {}, { quiet: true })) === 'refused') {
          setPracticeRefused(true);
          return 'refused';
        }
        if (!getSessionOn(OPERATOR_PLANE)) {
          setPracticeError(`Admin needs your verification code first. Type it below, then press ${FIRST_SAMPLE_WORDS.open} again.`);
          return null;
        }
      }
      const organisationId = await makePracticeSpace(accountSession.address, accountSession.accountId);
      setPlane(ACCOUNT_PLANE);
      setView({ kind: 'home' });
      setHomeTab('designs');
      setPracticeJustMade(organisationId);
      return organisationId;
    } catch (error) {
      console.error(error);
      setPlane(ACCOUNT_PLANE);
      setPracticeError(
        error instanceof ApiRefusal ? error.message : 'Your practice space could not be made. Nothing was changed on the server.',
      );
      return null;
    } finally {
      setPracticeBusy(false);
    }
  }

  // The camera's state. It lives here rather than in `Shell` because the
  // drawing Session 4 builds will read it too, and two copies would drift.
  const [lens, setLens] = useState<Lens>('cables');
  const [zoom, setZoom] = useState(100);

  // The open organisation's scope tree and design list, for the bar's path
  // and tree pop-over (ADR-0047 §2, §4). Fetched here rather than read off
  // `Home` — Home's own fetch is scoped to its own render and is gone once
  // a place is open. `[]` on failure or before load: never a fabricated
  // scope or design.
  const openOrganisationId = view.kind === 'place' ? view.organisation.organisationId : null;
  const [scopes, setScopes] = useState<Scope[]>([]);
  const [orgDesigns, setOrgDesigns] = useState<DesignSummary[]>([]);

  useEffect(() => {
    if (openOrganisationId === null) {
      setScopes([]);
      setOrgDesigns([]);
      return;
    }
    let cancelled = false;
    fetchScopes(openOrganisationId)
      .then((rows) => {
        if (!cancelled) setScopes(rows);
      })
      .catch(() => {
        if (!cancelled) setScopes([]);
      });
    fetchDesigns(openOrganisationId)
      .then((rows) => {
        if (!cancelled) setOrgDesigns(rows);
      })
      .catch(() => {
        if (!cancelled) setOrgDesigns([]);
      });
    return () => {
      cancelled = true;
    };
  }, [openOrganisationId]);

  // The most recent design per scope — same ordering Home groups by
  // (`sortDesignsByRecency`) — so a tree row or path part naming a scope
  // can open "that scope's first design" (the original brief) without
  // inventing which one that is.
  const firstDesignByScopeId = new Map<string, DesignSummary>();
  for (const design of sortDesignsByRecency(orgDesigns)) {
    if (!firstDesignByScopeId.has(design.scopeId)) {
      firstDesignByScopeId.set(design.scopeId, design);
    }
  }

  function selectScope(scopeId: string) {
    const design = firstDesignByScopeId.get(scopeId);
    if (!design) {
      // No design in this scope to switch to — the row/part still exists
      // (a closet can have nothing in it yet), but selecting it does
      // nothing visible, per the original brief.
      return;
    }
    setView((current) => (current.kind === 'place' ? { ...current, design } : current));
  }

  /** The bar's rename: the open design and the list it came from both take the new name. */
  async function renameOpenDesign(organisationId: string, designId: string, name: string) {
    await renameDesign(organisationId, designId, name);
    const named = name === '' ? null : name;
    setView((current) => (current.kind === 'place' && current.design.designId === designId ? { ...current, design: { ...current.design, name: named } } : current));
    setOrgDesigns((current) => current.map((d) => (d.designId === designId ? { ...d, name: named } : d)));
  }

  // On a phone a design opens on Find, the field view's first tab (ADR-0075); the canvas is a tab away.
  const openIn = useCallback(
    (place: Place) => (organisation: Organisation, design: DesignSummary) =>
      setView({ kind: 'place', place: place === 'racks' && isPhoneNow() ? 'inventory' : place, organisation, design }),
    [],
  );

  // A scanned label, once signed in: find its design among this account's organisations and open
  // the item there. A design this account cannot read is simply not found; nothing says it exists.
  useEffect(() => {
    if (!session || pendingScan === null) return undefined;
    let cancelled = false;
    const target = pendingScan;
    void (async () => {
      try {
        for (const organisation of await fetchOrganisations()) {
          const designs = await fetchDesigns(organisation.organisationId).catch(() => [] as DesignSummary[]);
          const design = designs.find((d) => d.designId === target.designId);
          if (design && !cancelled && isNodeOfKind(target.nodeId, 'Room')) {
            // #378: a door label points at a room on the building's floor plan; it opens the closet
            // named as the room, at its latest design, as clicking the room on the building stop does.
            const opened = await openDesign(organisation.organisationId, design.designId);
            const scopes = await fetchScopes(organisation.organisationId).catch(() => [] as Scope[]);
            const door = doorScan(readPlain(opened.bytes), target.nodeId, design.scopeId, scopes, designs);
            if (cancelled) return;
            setPendingScan(null);
            if (door.kind === 'open') {
              setScanNotice(null);
              // ADR-0094: the closet opens, and offers "Verify this closet" beside it.
              setScanRequest({ designId: door.design.designId, nodeId: target.nodeId, door: true });
              setView({ kind: 'place', place: 'inventory', organisation, design: door.design });
            } else setScanNotice(doorScanNotice(door));
            return;
          }
          if (design && !cancelled) {
            setPendingScan(null);
            setScanNotice(null);
            setScanRequest({ designId: target.designId, nodeId: target.nodeId });
            setView({ kind: 'place', place: 'inventory', organisation, design });
            return;
          }
        }
        if (!cancelled) {
          setPendingScan(null);
          setScanNotice("That label is for a design you can't open. Ask a steward of that design for access.");
        }
      } catch {
        if (!cancelled) {
          setPendingScan(null);
          setScanNotice('Fathom could not open that label just now. Scan it again.');
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [session, pendingScan]);

  // Home's Recent row: a device opened lately, on the rack, in its design.
  const openDevice = useCallback(
    (organisation: Organisation, design: DesignSummary, chassisId: string) =>
      setView({ kind: 'place', place: 'racks', organisation, design, openDevice: chassisId }),
    [],
  );

  // ADR-0046 §3: "An account with exactly one place to go lands there
  // directly." `Home` decides whether that is true; this decides what it
  // means, which the component deliberately left to its caller. Racks,
  // because the drawing is the product and Inventory is the other way to
  // reach the same graph.
  //
  // Once per sign-in: after that, going back to Home must stay on Home.
  const [directEntrySession, setDirectEntrySession] = useState<string | null>(null);
  const handleDirectEntry = useCallback((entry: DirectEntry) => {
    setDirectEntrySession(getSessionOn(ACCOUNT_PLANE)?.sessionId ?? null);
    setView({
      kind: 'place',
      place: isPhoneNow() ? 'inventory' : 'racks',
      organisation: entry.organisation,
      design: entry.design,
    });
  }, []);

  // ADR-0056 decisions 1 and 2: while the deployment is on its first run
  // this is the only screen, and it holds even once its own sign-in has made
  // a session — the password is set but the authenticator is not, and that
  // session may do nothing else until it is.
  //
  // **What lands on Home is the session its last step makes, not the one it
  // started with.** The mid-flow session is `A0`: a password and nothing
  // else, minted before the authenticator existed. Every ordinary route
  // takes it the moment the code is confirmed, because the setup gate reads
  // the account's live credentials on each request rather than the session's
  // assurance — but `POST /admin/operators/self/key` refuses `A0` outright
  // (`operators.rs`), which is the one press the Site entry below makes. So
  // the flow ends by signing in again with the code, and this lands on an
  // `A0T` session the console takes; the entry works on the first press
  // rather than taking itself away for the rest of the session.
  //
  // **And when it hands the person to the door** — the sign-in after the
  // password failed, or they took step 5's way out because their app was not
  // giving them a usable code: the token is spent and there is no step left
  // to show, so the door takes over with the address filled in and the
  // sentence the flow chose (`FirstRun.tsx`'s `PASSWORD_SET_NOTICE` or
  // `AUTHENTICATOR_SET_NOTICE`).
  //
  // **This gate is the state route's answer, freshly asked.** `firstRunDone`
  // below is not this page's guess: the flow asks `GET /setup/state` again
  // before it calls, and calls only when the server says `done` or does not
  // answer at all. A server still saying `pending` keeps the flow on screen
  // with its own sentence and never reaches here — which is the only way
  // this branch and the server can agree about which screen a deployment is
  // on. The bit read at boot still says `pending` in this page's memory, so
  // something has to carry the newer answer, and this is it.
  if (firstRun || (setupCode !== null && !session)) {
    return (
      <FirstRun
        initialCode={setupCode ?? undefined}
        onDone={() => {
          setFirstRunDone(true);
          setSetupCode(null);
        }}
        onUseTheDoor={(address, notice) => {
          setFirstRunDone(true);
          setSetupCode(null);
          setSignInAddress(address);
          setSignInNotice(notice);
          setDoor('sign-in');
        }}
      />
    );
  }

  // ADR-0057 decision 4: nothing is drawn until this tab has finished
  // trying to restore an account session of its own — a door that
  // appeared and was then replaced by a successful restore would be a door
  // that existed, exactly the reason the setup-state gate just below waits
  // too.
  if (!session && restoringSession) {
    return (
      <div className="signin">
        <div className="signin__card">
          <h1 className="signin__title">Fathom</h1>
          <p className="signin__subtitle">Checking for a signed-in session…</p>
        </div>
      </div>
    );
  }

  // Nothing is drawn until the server has said which of the two screens this
  // deployment is on. A door that appeared and was then replaced by the
  // first-run flow would be a door that existed.
  if (!session && setupState.status === 'loading') {
    return (
      <div className="signin">
        <div className="signin__card">
          <h1 className="signin__title">Fathom</h1>
          <p className="signin__subtitle">Asking the server whether this deployment is set up…</p>
        </div>
      </div>
    );
  }

  if (!session) {
    const toSignIn = (address?: string, notice?: string) => {
      setSignInAddress(address);
      setSignInNotice(notice ?? null);
      setDoor('sign-in');
    };
    if (door === 'enrol') {
      return (
        <Enrol
          initialToken={invitationToken ?? undefined}
          onUseExistingKey={() => setDoor('sign-in')}
        />
      );
    }
    if (door === 'reset') {
      return <Reset initialToken={resetToken ?? undefined} onUseSignIn={toSignIn} />;
    }
    // One link under the card (ADR-0056 decision 6): the reset door. The
    // invitation has its own address and the setup door is the server's call,
    // so neither is offered here.
    return (
      <SignIn
        onForgotPassword={() => setDoor('reset')}
        initialAddress={signInAddress}
        notice={signInNotice}
      />
    );
  }

  // The invitation link, opened while signed in: say what it is, and let the
  // person choose. Signing out is theirs to press, and then the door above
  // takes the token.
  if (invitationToken !== null && door === 'enrol' && !inviteDismissed && !enrolDoorShown.current) {
    return (
      <InviteWhileSignedIn
        address={session.address}
        busy={leavingForInvite}
        onBack={() => setInviteDismissed(true)}
        onSignOutAndUse={() => {
          setLeavingForInvite(true);
          // The same function the bar's "Sign out" uses. The session is gone
          // either way (`signOut` clears it first and only then reports a
          // failed network call), so the door above shows with the token.
          void signOut()
            .catch(console.error)
            .finally(() => setLeavingForInvite(false));
        }}
      />
    );
  }

  if (connectQuery !== null && session.kind === 'steward') {
    return (
<Arriving>
      <ConnectAiApp
        query={connectQuery}
        onLeave={() => {
          window.history.replaceState(null, '', '/');
          setConnectQuery(null);
        }}
      />
</Arriving>
    );
  }

  // The organisation claim screen (ADR-0057 decision 5). Needs a steward
  // session to redeem against, so it never renders for the operator plane.
  if (claiming !== null && session.kind === 'steward') {
    return (
<Arriving>
      <ClaimOrganisation
        accountAddress={session.address}
        accountId={session.accountId}
        initialToken={claiming.token}
        initialNoticeAddress={claiming.noticeAddress}
        onDone={() => {
          setClaiming(null);
          // A claimed organisation is somewhere to draw: land on its designs, not back in the console (r30-small).
          setHomeTab('designs');
        }}
        onCancel={() => setClaiming(null)}
      />
</Arriving>
    );
  }

  // ADR-0055 client (a): the typed refusal routes here, and nowhere else is
  // reachable from this session until the authenticator app is enrolled.
  if (appCodeNeeded === true) {
    return (
<Arriving>
      <Account
        address={session.address}
        purpose="app-code"
        onDone={() => setAppCodeNeeded(false)}
      />
</Arriving>
    );
  }

  // The account menu's own rows (ADR-0047 §3): each present only when it
  // acts, and only the person's own things (ADR-0060 decision 7). Admin is a
  // Home tab, offered only on a host the console answers on, and gone once
  // the server has said this account holds no operator custody.
  const accountSession = getSessionOn(ACCOUNT_PLANE);
  const accountSessionOpen = accountSession !== null;
  // Admin is a tab of Home, so while the account session is still there the
  // bar is the account's on Admin too. Only an operator session with no
  // account beside it says what it is: a ulid's "initials" would be two digits.
  const account =
    session.kind === 'operator' && accountSession === null
      ? { initials: 'OP', address: session.address }
      : { initials: ownInitials((accountSession ?? session).address), address: (accountSession ?? session).address };
  const backToHome = (tab: HomeTab = 'designs') => {
    setHomeTab(tab);
    setView({ kind: 'home' });
    setPlane(ACCOUNT_PLANE);
  };
  // ADR-0111: from a design's page to Purchases, in the organisation the design is in.
  const toPurchases = () => {
    if (view.kind === 'place') writePref(homeOrganisationKey(getSessionOn(ACCOUNT_PLANE)?.accountId ?? null), view.organisation.organisationId);
    backToHome('purchases');
  };
  const openPurchase = (purchase: string) => {
    askToOpenPurchase(purchase);
    toPurchases();
  };
  const startOrder = (lines: { model: string; quantity: number }[]) => {
    if (view.kind === 'place') askToStartOrder({ organisation: view.organisation.organisationId, lines });
    toPurchases();
  };
  // "Claim it now" (ADR-0057 decision 5): switches to the account plane and
  // carries the freshly minted claim across so ClaimOrganisation needs no typing.
  // The bar's four views from Home or Admin: the design last open, in that
  // view, back on the account plane (ADR-0055 decision 1: the account session
  // is still there, so this is a change of plane, not a sign-in). Absent with
  // nothing to go back to. The look and the Sheet are chosen the way the
  // places themselves choose them (`RacksPlace`, `InventoryPlace`).
  const backToDesign: ShellProps['mainView'] =
    lastPlace !== null && accountSessionOpen
      ? {
          value: null,
          backTo: designTitle(lastPlace.design),
          onChange: (next) => {
            const place: Place = next === 'diagram' || next === 'canvas' ? 'racks' : 'inventory';
            if (place === 'racks') saveLook(accountSession.accountId, lastPlace.design.designId, next === 'diagram' ? 'diagram' : 'rack');
            else saveSheet(next === 'sheet');
            if (!LENSES_IN[place].includes(lens)) setLens('cables');
            setView({ ...lastPlace, place, openDevice: undefined });
            setPlane(ACCOUNT_PLANE);
          },
        }
      : undefined;
  const claimNow = (claim: OrganisationClaim) => {
    setView({ kind: 'home' });
    setPlane(ACCOUNT_PLANE);
    setClaiming({ token: claim.token, noticeAddress: claim.noticeAddress });
  };
  // The account's own screens, from Admin too: they are the account plane's.
  const openAccount = (focus?: 'browsers' | 'mail') => {
    setPlane(ACCOUNT_PLANE);
    setAccountFocus(focus);
    setAccountOpen(true);
  };
  const menu =
    session.kind === 'operator' && !accountSessionOpen ? (
      <PopoverRow current>Admin</PopoverRow>
    ) : (
      <>
        <PopoverRow onSelect={() => openAccount()}>Your account</PopoverRow>
        <PopoverRow onSelect={() => openAccount('browsers')}>Signed-in browsers</PopoverRow>
        {/* The bar adds the theme and Sign out beneath these. */}
      </>
    );

  // Home's Admin tab (ADR-0060 decision 7): choosing it starts the operator
  // sign-in at once; this is what the tab shows meanwhile. ADR-0057 decision
  // 2: a live account session endorses Admin, and one whose own
  // second-factor proof has gone stale needs a current code beside it.
  // Once the operator session is in view the tab shows the console itself.
  const admin =
    session.kind === 'operator'
      ? {
          onOpen: () => {},
          panel: (
            <Arriving>
              <Console operatorId={session.address} onClaimNow={accountSessionOpen ? claimNow : undefined} />
            </Arriving>
          ),
        }
      : consoleHost && !custodyRefused && !waitingInvitee
      ? {
          onOpen: () => void enterConsole(() => {}),
          panel: operatorCodePending ? (
            <AdminCodePromptForm
              enteringConsole={enteringConsole}
              operatorCode={operatorCode}
              onCodeChange={setOperatorCode}
              onSubmit={(event, close) => void submitOperatorCode(event, close)}
            />
          ) : (
            <>
              <p className="home__muted">The server's own console: accounts, organisations, operators and settings.</p>
              <button type="button" className="btn" disabled={enteringConsole} onClick={() => void enterConsole(() => {})}>
                {enteringConsole ? 'Opening Admin…' : 'Open Admin'}
              </button>
            </>
          ),
        }
      : undefined;

  // Everything the two views share. `canUndo`/`canRedo`/`onUndo`/`onRedo`
  // are a stub HERE — always present, always disabled — because Home has no
  // open design to undo anything in; `DesignPlace.tsx` overrides all four
  // with the live ones (ADR-0053 §1, off `document/undo.ts`'s `undoable`)
  // the moment a place actually renders, so the bar's chips are real
  // wherever a design is open.
  // The amber Admin pill: the same gate as Home's Admin tab (console host, and
  // not yet refused for want of operator custody). Display only.
  const adminPill =
    session.kind === 'operator'
      ? { current: true }
      : // Sign-off batch 5: Home at a tablet's width already shows the Admin tab, so the pill stays out of the bar.
        admin !== undefined && !(view.kind === 'home' && tablet)
        ? {
            onSelect: () => {
              setHomeTab('admin');
              setView({ kind: 'home' });
              admin.onOpen();
            },
          }
        : undefined;
  const common = {
    menu,
    adminPill,
    presence: [],
    canUndo: false,
    canRedo: false,
    onUndo: () => {},
    onRedo: () => {},
    account,
    editor: null,
    lens,
    onLensChange: setLens,
    zoom,
    onZoomIn: () => setZoom((z) => Math.min(400, z + 10)),
    onZoomOut: () => setZoom((z) => Math.max(10, z - 10)),
    // Sign-off r74: Home's Work tab, every site's work. In a design, DesignPlace makes it the design's fifth view (ui-r1-work).
    work: accountSessionOpen ? { on: view.kind === 'home' && homeTab === 'work', onOpen: () => backToHome('work') } : undefined,
  };

  if (session.kind === 'operator' && !accountSessionOpen) {
    // An operator session with no account beside it: the console alone, under
    // the bar. No design is reachable from an operator session at all
    // (`admin.rs`'s module header), so neither place is marked.
    return (
      <Shell {...common} pageName="Admin" place={null} path={[{ label: 'Admin' }]} tree={null} onPlaceChange={() => {}}>
        <Arriving>
          <Console operatorId={session.address} />
        </Arriving>
      </Shell>
    );
  }

  // Home, and Admin as one of Home's tabs (ADR-0060 decision 7): one bar, one
  // rail, one title and one tab row, whichever plane is in view. Requests are
  // signed by the plane their path belongs to (`sessionForPath`), so Home's
  // own reads stay the account's while the console's are the operator's.
  // ADR-0055 client (a): the account's own credential screen, from the account menu. Sign-off ui-r1-rules: a page
  // inside the app, under the same bar, not a card of its own; the brand and Back both leave it.
  if (accountOpen && session.kind === 'steward') {
    const closeAccount = () => {
      setAccountOpen(false);
      setAccountFocus(undefined);
      setMailToken(undefined);
    };
    return (
      <Shell
        {...common}
        pageName="Your account"
        place={null}
        path={[{ label: 'Your account' }]}
        tree={null}
        onPlaceChange={() => {}}
        mainView={backToDesign}
        onHome={() => {
          closeAccount();
          backToHome();
        }}
      >
        <Arriving>
          <Account
            address={session.address}
            focus={accountFocus}
            mailToken={mailToken}
            onClose={closeAccount}
            onTypeItYourself={(organisationId) =>
              setView((v) =>
                v.kind === 'place' && v.organisation.organisationId === organisationId
                  ? { ...v, organisation: { ...v.organisation, typeItYourself: true } }
                  : v,
              )
            }
          />
        </Arriving>
      </Shell>
    );
  }

  if (view.kind === 'home' || session.kind === 'operator') {
    return (
      <Shell
        {...common}
        pageName="Home"
        place={null}
        path={[]}
        tree={null}
        // No view is reachable from Home until a design has been open: a view
        // needs a design, and Home is where you pick one.
        onPlaceChange={() => {}}
        mainView={backToDesign}
        // ADR-0055 decision 1: the account session did not end when the
        // operator's began, so from Admin, Home is a change of plane.
        onHome={session.kind === 'operator' ? () => backToHome() : undefined}
      >
        <PhoneHomeScan onScan={setPendingScan} />
        <Arriving>
        <Home
          address={account.address}
          // A design the person opened from Home (their first, or the sample) is a choice made here: coming back
          // must stay on Home, the same latch direct entry sets.
          onOpenRacks={(organisation, design) => {
            setDirectEntrySession(accountSessionId);
            // Sign-off r60: back on the place it was left on, Canvas unless that was Inventory.
            openIn(loadResume(getSession()?.accountId ?? null, design.designId).place ?? 'racks')(organisation, design);
          }}
          onOpenInventory={(organisation, design) => {
            setDirectEntrySession(accountSessionId);
            openIn('inventory')(organisation, design);
          }}
          onOpenDevice={(organisation, design, chassisId) => {
            setDirectEntrySession(accountSessionId);
            openDevice(organisation, design, chassisId);
          }}
          onDirectEntry={directEntrySession === accountSessionId ? undefined : handleDirectEntry}
          notice={consoleRefusal ?? scanNotice}
          onClaimOrganisation={() => setClaiming({})}
          tab={homeTab}
          onTabChange={(tab) => {
            if (tab === 'admin') setHomeTab(tab);
            else backToHome(tab);
          }}
          onWaitingInviteeChange={setWaitingInvitee}
          admin={admin}
          practice={
            admin !== undefined && !practiceRefused
              ? {
                  onMake: makePractice,
                  busy: practiceBusy || enteringConsole,
                  error: practiceError,
                  justMade: practiceJustMade,
                  onOpened: () => setPracticeJustMade(null),
                  codePrompt: operatorCodePending && codeAskedBy === 'practice' ? (
                    <AdminCodePromptForm
                      enteringConsole={enteringConsole}
                      operatorCode={operatorCode}
                      onCodeChange={setOperatorCode}
                      onSubmit={(event, close) => void submitOperatorCode(event, close)}
                    />
                  ) : null,
                }
              : undefined
          }
          own={
            admin !== undefined
              ? {
                  onMake: makeOwn,
                  busy: ownBusy || (enteringConsole && codeAskedBy === 'own'),
                  error: ownError,
                  notice: ownNotice,
                  codePrompt:
                    operatorCodePending && codeAskedBy === 'own' ? (
                      <AdminCodePromptForm
                        enteringConsole={enteringConsole}
                        operatorCode={operatorCode}
                        onCodeChange={setOperatorCode}
                        onSubmit={(event, close) => void submitOperatorCode(event, close)}
                        hint={MAKE_CODE_HINT}
                        submitLabel="Check the code"
                      />
                    ) : null,
                }
              : undefined
          }
        />
        </Arriving>
      </Shell>
    );
  }

  // The path: the organisation, then the chain of scopes actually returned
  // for the open design's scope (`pathTo` — root-most first, stopping at
  // whatever ancestor came back, never inventing one it did not). The
  // organisation goes Home, a scope with a design opens its latest one, and
  // the design's own crumb opens the tree to switch.
  const scopeChain = pathTo(scopes, view.design.scopeId);
  const path: PathPart[] = [
    { label: view.organisation.displayName, onSelect: () => setView({ kind: 'home' }), hint: 'Home' },
    // The root scope is made with the organisation and carries its name; showing both read as a stutter.
    ...scopeChain.filter((scope, i) => !(i === 0 && scope.displayName === view.organisation.displayName)).map((scope) =>
      // The design's own folder would only reopen the design already open; the name's menu switches.
      firstDesignByScopeId.has(scope.scopeId) && scope.scopeId !== view.design.scopeId
        ? { label: scope.displayName, onSelect: () => selectScope(scope.scopeId), hint: `Open ${scope.displayName}'s latest design` }
        : { label: scope.displayName },
    ),
    {
      label: designTitle(view.design),
      opensTree: true,
      rename: canDrawFor(view.design.capability) ? { onRename: (name: string) => renameOpenDesign(view.organisation.organisationId, view.design.designId, name) } : undefined,
    },
  ];

  // The tree: the forest built from every scope the caller may at least
  // read, one `PopoverRow` per scope, indented by how deep the row sits in
  // that forest (not the server's own `depth`, which would over-indent a
  // scope whose ancestors were withheld). The open design's own scope is
  // marked current.
  const forest = buildScopeForest(scopes);

  const shellPlaceProps = {
    ...common,
    place: view.place,
    path,
    tree: (
      <ScopeTree
        nodes={forest}
        currentScopeId={view.design.scopeId}
        onSelectScope={selectScope}
        hasDesign={(scopeId) => firstDesignByScopeId.has(scopeId)}
      />
    ),
    onPlaceChange: (place: Place) => {
      if (!LENSES_IN[place].includes(lens)) setLens('cables');
      setView({ ...view, place });
    },
    onHome: () => setView({ kind: 'home' }),
    // ADR-0074: zooming out of the closet draws these folders as the building, site and estate.
    places: {
      scopes,
      currentScopeId: view.design.scopeId,
      designScopeIds: orgDesigns.map((d) => d.scopeId),
      onOpenScope: selectScope,
      floorPlan: {
        organisationId: view.organisation.organisationId,
        designs: orgDesigns,
        onDesignMade: (design: DesignSummary) => setOrgDesigns((current) => [...current, design]),
      },
      overview: {
        organisationId: view.organisation.organisationId,
        designs: orgDesigns,
        onScopeChanged: (scope: Scope) => setScopes((current) => current.map((s) => (s.scopeId === scope.scopeId ? scope : s))),
      },
    },
  };

  // ADR-0046 §8: Inventory is basic-but-real now, not a placeholder — both
  // places are mounted beneath `DesignPlace`, which holds the one
  // `Document`/`SaveQueue` (`useDesignSession`) the two share, so choosing
  // between them here never reloads the design or drops a queued save.
  return (
    <TypeItYourself.Provider value={view.organisation.typeItYourself}>
      <TermixOrganisation.Provider value={view.organisation.organisationId}>
<Arriving>
      <DesignPlace
        {...shellPlaceProps}
        organisationId={view.organisation.organisationId}
        organisationName={view.organisation.displayName}
        designId={view.design.designId}
        onZoomChange={setZoom}
        capability={view.design.capability}
        scopeId={view.design.scopeId}
        openDevice={view.openDevice}
        onOpenPurchase={openPurchase}
        onStartOrder={startOrder}
        scanRequest={scanRequest}
        onOpenScan={setPendingScan}
      />
</Arriving>
      </TermixOrganisation.Provider>
    </TypeItYourself.Provider>
  );
}

/**
 * The operator this browser already holds a key for, or `null`.
 *
 * `crypto/keys.ts` files an operator's key under `operator:<id>`
 * (`api/constants.ts`'s `keySlot`), and IndexedDB is per origin, so the slots
 * this reads belong to this install and no other.
 */
async function operatorSlotHeldHere(): Promise<string | null> {
  try {
    const { enrolled } = await listKeySlots();
    for (const slot of enrolled) {
      const who = identityOfSlot(slot);
      if (who.kind === PRINCIPAL_KIND_OPERATOR && who.id !== '?') {
        return who.id;
      }
    }
  } catch {
    // No storage, or a browser that refuses it: the bootstrap below is the
    // honest fallback, not an error worth showing.
  }
  return null;
}

interface ScopeTreeProps {
  nodes: ScopeTreeNode[];
  currentScopeId: string;
  onSelectScope: (scopeId: string) => void;
  /** Whether choosing a scope has a design to open; a row without one says so. */
  hasDesign: (scopeId: string) => boolean;
}

/**
 * The path's tree pop-over content: `buildScopeForest`'s forest, flattened
 * into `PopoverRow`s in forest order, indented per level. Several roots is
 * the ordinary case (an ancestor the caller may not read is simply absent —
 * `scopes.ts`'s own doc), so this walks every root, not one tree.
 */
function ScopeTree({ nodes, currentScopeId, onSelectScope, hasDesign }: ScopeTreeProps) {
  if (nodes.length === 0) {
    return <PopoverRow muted>No other places to open yet.</PopoverRow>;
  }
  return (
    <>
      {nodes.map((node) => (
        <ScopeTreeRows
          key={node.scope.scopeId}
          node={node}
          depth={0}
          currentScopeId={currentScopeId}
          onSelectScope={onSelectScope}
          hasDesign={hasDesign}
        />
      ))}
    </>
  );
}

interface ScopeTreeRowsProps {
  node: ScopeTreeNode;
  depth: number;
  currentScopeId: string;
  onSelectScope: (scopeId: string) => void;
  hasDesign: (scopeId: string) => boolean;
}

/** Whether this scope or any below it holds a design. */
function hasDesignWithin(node: ScopeTreeNode, hasDesign: (scopeId: string) => boolean): boolean {
  return hasDesign(node.scope.scopeId) || node.children.some((child) => hasDesignWithin(child, hasDesign));
}

function ScopeTreeRows({ node, depth, currentScopeId, onSelectScope, hasDesign }: ScopeTreeRowsProps) {
  const openable = hasDesign(node.scope.scopeId) || node.scope.scopeId === currentScopeId;
  // A folder whose designs sit in the folders under it is not empty (the owner, 2026-10-31).
  const empty = !openable && !hasDesignWithin(node, hasDesign);
  return (
    <Fragment>
      <PopoverRow
        current={node.scope.scopeId === currentScopeId}
        muted={!openable}
        disabled={!openable}
        onSelect={() => onSelectScope(node.scope.scopeId)}
      >
        <span style={{ paddingLeft: `${depth * 12}px` }}>
          {node.scope.displayName}
          {empty && ' (no designs yet)'}
        </span>
      </PopoverRow>
      {node.children.map((child) => (
        <ScopeTreeRows
          key={child.scope.scopeId}
          node={child}
          depth={depth + 1}
          currentScopeId={currentScopeId}
          onSelectScope={onSelectScope}
          hasDesign={hasDesign}
        />
      ))}
    </Fragment>
  );
}
