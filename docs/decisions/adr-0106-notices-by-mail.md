# ADR-0106: Notices by mail

**Status:** accepted 2026-12-12 as built, for the owner to confirm on Sign-offs. The owner approved
Sign-offs card r169 (the feature-complete threads), whose thirteenth thread is "notices by mail"
(#53, first half). ADR-0085 decided what Fathom mails; this records how part two was built and the
defaults chosen where ADR-0085 left a choice.

**Builds on:** ADR-0085 (decisions 2 to 8), ADR-0055 decision 7 (reset by mail), ADR-0072 (AI
keys), ADR-0084 (orders), the Work tab's W- numbers.
**Keeps:** NIST SP 800-63B rev 4 §3.1.1.2, as ADR-0055 and ADR-0100 quote it (re-read 2026-12-11
for ADR-0100): email is never an authenticator. No mail here signs anyone in or does anything on a
GET.

## Decided

1. **Where notices go.** The sign-in itself when it is an email address; otherwise, or when a
   person wants another, an address they add. An added address is used only once its link is
   opened by the same account, signed in (`#mail-confirm=`, a 32-byte random token kept as its
   SHA-256, good for 24 hours, one resend a minute). The address notices went to before is told it
   changed, with the new one masked. Both addresses are sealed under `fathom/mail/people/v1`.

2. **Who gets a work notice: the assignee, never for their own change.** Notices come from the
   estate index's rebuild after a save: the work rows before and after are compared, and the
   assignee is told of assigned, a step that did not go to plan, started and done. The author of
   any version in the range is not told about it, and the assignee must still be a member of the
   organisation. "Due tomorrow" is checked once a day per organisation. **Not built:** notices to a
   team (Fathom has no team assignee on work yet), "a comment that names you" (no mentions yet),
   and the order's "IPs added" follow-up. Each is a later change.

3. **Orders.** The person who places an order gets a receipt; they are told when it is finished
   by someone else. Both open the Work page, where orders are.

4. **Defaults** are ADR-0085 decision 4's: at once for assigned, did not go to plan, order placed
   and order finished; in the daily digest for started, done and due tomorrow. The digest goes at
   07:00 UTC unless the person picks another hour (shown in their own time), and only when
   something happened. More than 30 notices in an hour go to the digest for the rest of it.

5. **Security mails, always on:** a sign-in from a new place (a browser not seen before on that
   /24 of IPv4 or /48 of IPv6, kept only as a keyed hash; an account's first sign-in is not mailed), an AI key stopped by someone else or
   by an operator, and a changed notice address. **Device approval by mail** (ADR-0065 decision 6)
   is left to its own change: it is part of approving a device, not a notice.

6. **Titles.** A root Steward may turn work titles and order types out of notices for their
   organisation (ADR-0085 decision 3); the mail then says "W-12 was assigned to you." and no more.

7. **Headers.** Work and order mails carry `References` naming the work item, so mail apps thread
   them, and `List-Unsubscribe` with one HTTPS URL plus `List-Unsubscribe-Post:
   List-Unsubscribe=One-Click` (RFC 8058 §3.1, as ADR-0085 records it, read 2026-11-02). The URL
   holds a keyed hash only the mail carried; a POST turns that kind off, a GET changes nothing and
   opens the choices. Security mails carry neither.

8. **No new chain entry types.** Choices, addresses and the titles switch are settings in their
   own tables (`0136`), not history: a new entry type would have to widen the one constraint every
   migration must keep whole, for no reader.

## Consequences

- Reset by mail is now refused for an account without a password and a confirmed app code (the
  attack round on the reset path, 2026-12-12): a reset must never be the only thing between a
  mailbox and an account.
- Work notices need Mail set up and `FATHOM_PUBLIC_URL`; without them nothing is written.
- A notice never undoes the act that caused it: it is written under a savepoint and a failure is
  logged.
