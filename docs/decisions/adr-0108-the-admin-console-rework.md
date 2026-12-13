# ADR-0108: The Admin console rework

**Status:** accepted 2026-12-12. The owner approved Sign-offs card r169 (the feature-complete threads), whose
fifteenth thread builds ADR-0068 point 5's Admin rework. The two choices on its mockups were settled by the
director on the recommended picks (A and A); the look waits on the owner's sign-off.

## Decisions

1. **Health first, then a list of sections on the left.** Admin opens on Health. The list is the one Steward
   uses (`components/ui/SideRail.tsx`, moved out of `organisation.css`): Health on its own, then People
   (Accounts, and Invitations once one is made), Watch (Security, History), What it runs (Engines, Firmware, AI),
   Settings (Server, Mail). On a phone the list is a picker. Old addresses keep working: `#admin/activity` opens
   History, `#admin/settings` opens Server.
2. **Health's six tiles:** Server (version, uptime, database answer time), Backups (the backup service's own
   status, `GET /admin/backups`), Key file, Database (its size: the server cannot measure the disk, so it says what
   it can), Save history (a links-only walk of the site chain, cached ten minutes) and Mail. A tile is amber when
   it needs the admin; the rail's Health entry gets a dot and the bar's Admin pill shows the count
   (amber tiles plus signatures waiting). The pill stays outlined, never filled (ui-r1-rules; Sign-offs batch 3, A).
3. **The key file is ticked off by hand.** Fathom cannot see where an operator keeps it, so "I checked the copy" is
   a sealed site entry (`admin_check_recorded`), and the tile turns amber after 90 days or when it never was.
4. **A second admin signs from the console.** `GET /admin/pending` lists every operator request and settings
   change still open, each row's seal re-checked, with whether the caller may sign it (`0015` §G's seconder rule,
   read by the server). The signing card names what is agreed to and waits for "I know X and expected this". The
   signature is the browser's operator key over the bytes that already existed (`operator_second_bytes`,
   `setting_second_bytes`). An operator request can now be cancelled (`operator_request_cancelled`), the twin of
   cancelling a setting.
5. **A new admin's setup code is shown once to the admin who asked, never mailed** (Sign-offs choice 1 A;
   ADR-0055 decision 7). `POST /admin/operators/{operator}/setup-code` answers only the requester, only while the
   seat is live and its account was never set up (decision 6); a new code ends the one before. The page shows it with
   Copy, Download, Print and its `/setup#op_…` address; the code after the `#` never reaches a log. The new admin
   opens that address and sets a first password.
6. **A setup code another admin issued sets a first password and nothing more.** Applying an operator request
   binds an account that already exists at the address, and redeeming a setup code used to set the password
   whatever was there: anyone holding a colleague's code could have replaced an existing person's password.
   `spend_setup_token` now says who issued the code, and redemption refuses a code issued by someone else unless
   the account was **never set up: no password, no passkey, no browser key, no app code and never signed in.** A
   live account that has any of these sets nothing from the code; its owner accepts the seat by signing in with
   their own credential. The first admin's own setup (the token file) is unchanged.
7. **Security reads four signals from the save history,** each switchable: many failed sign-ins (ten or more in a
   clock hour), a server admin signing in from an address they have not used, at an hour more than an hour from
   every hour they usually do (five sign-ins make the baseline; hours in UTC), and a new server admin. Only entries
   that verify are read; a broken entry is the save history's alarm. An admin answers a flag "Looks fine" or
   "Looked into it" (`security_flag_decided`), only on a flag the history raises now (ids are predictable, so an
   answer cannot wait ahead of its event), never on a flag about themselves, and an answer dated before its flag
   does not stand. **Switching a signal off is a settings change** (`security_signals`)
   that a second admin signs, since turning an alarm off is what someone in the wrong seat would do.
8. **History** is Activity with a filter by kind, person and day, grouped by day, and three or more of the same
   act by the same person from the same address folded into one line that opens.
9. **An admin and the seat they asked for are a sponsor pair: neither may ever second the other.** `0015` §G kept
   a seat from signing for the admin who asked for it; the reverse was open, so one person could ask for a seat,
   redeem its code and be both signatures. Every two-admin act now needs someone outside the pair
   (`operators::sponsor_pair`, used by the eligibility count, the console's Sign button and both seconding verbs;
   `0301` adds the same clause to `0015` §G's database fence).
10. **The operator-request sweep applies each request on its own.** Applying binds the address's existing account
    (read under `app.account_custody`, which the sweep did not set, so it met the unique address and failed every
    due request with it). Each request now runs in its own savepoint: one that cannot apply is logged, stays
    pending for an admin to cancel, and the rest apply.

## Not done here

- Engines' "pinned by N designs" column comes with engine pinning (#466).
- Entry types live in `0301_admin_console_entry_types.sql`, which redefines the whole list: `0190`'s union,
  `0300`'s `design_engine_pinned` (engine pinning, #466, landing first) and these three.
