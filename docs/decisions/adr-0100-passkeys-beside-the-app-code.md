# ADR-0100: Passkeys beside the app code

**Status:** accepted 2026-12-11. The owner approved Sign-offs card r169 (the feature-complete
threads), whose fifth thread is "a passkey as the phishing-resistant second factor" (#53, second
half). How a passkey sits beside the app code is on its own Sign-offs card, with the recommended
pick built.

## What exists today

- Sign-in is a password and then a second factor, the authenticator app's six digits or a recovery
  code (ADR-0055, ADR-0056, ADR-0057). A probe without a code answers `second factor needed` and
  leaves the challenge unspent, so the second step posts once.
- `FATHOM_PUBLIC_URL` (ADR-0085, mail) is the address people open Fathom at.
- Admin design §15.4 decided that WebAuthn is **hand-written**: no crate passes the dependency bar,
  ES256 only, the COSE key parsed by hand, the DER parse fuzzed.

## What the texts say (looked up 2026-12-11)

- **NIST SP 800-63B-4** (pages.nist.gov/800-63-4, read 2026-12-11). At AAL2, "Verifiers SHALL offer
  at least one phishing-resistant authentication option". Appendix B, syncable authenticators: they
  are allowed at AAL2; the verifier "SHALL indicate that UV is preferred and SHALL inspect responses
  to confirm the value of the UV flag"; without user verification the authenticator counts as
  single-factor cryptographic; the BE and BS flags MAY be used; a missing attestation SHOULD NOT
  block use.
- **W3C Web Authentication Level 3**, Recommendation of 25 August 2026
  (w3.org/TR/2026/REC-webauthn-3-20260825/): §7.1 registering a credential, §7.2 verifying an
  assertion, §5.8.1.2 the Limited Verification Algorithm for `clientDataJSON`, §6.1 authenticator
  data, §13.5.3 cryptographic challenges, §14.6.1 user handle contents.
- **Browsers that leave `crossOrigin` out of `clientDataJSON`:** WebKit bug 275357 (Safari 17, open
  when read 2026-12-11) and Mozilla bug 1888851 (Firefox 124's key order, fixed in 128/129; a
  comment says `crossOrigin` is not always present). §7.2 refuses only a `crossOrigin` that is
  present and true.

## Decisions

1. **A passkey stands beside the app code, never instead of it.** An account adds a passkey only
   once its authenticator app is confirmed. Adding one asks for the current password and code, as
   replacing the authenticator app does (ADR-0057 decision 3); removing one asks for the code. Both
   sign out the account's other browsers. The code is checked (and charged) before the password,
   so guessing the password needs a fresh code each time; refusals that need no secret come before
   both, so none of them spends a recovery code.
   The app code and the recovery codes stay the way back from a lost device. At sign-in a passkey
   answers the second step in place of a typed code; the password is still asked first. This meets
   800-63B-4's "offer at least one phishing-resistant option" without making a lost phone a locked
   account. *Instead of* is the alternative on the card, not built.
2. **Hand-written verification, as §15.4 decided** (`crates/fathom-server/src/webauthn.rs`). ES256
   (-7) only. The COSE key must hold exactly kty 2, alg -7, crv 1, x and y, and the point must be on
   the curve. `clientDataJSON` is checked by the byte prefix of §5.8.1.2, widened only to accept
   `crossOrigin` absent as well as false; a later `crossOrigin` or any `topOrigin` is refused.
   Authenticator data must have UP; BS without BE is refused; every byte must be accounted for.
   DER signatures are parsed strictly and fuzzed; **high-S is normalised, not refused** (§15.3 left
   it open; an authenticator has no reason to produce low-S and ECDSA accepts both).
3. **Attestation is `none` and is not checked.** 800-63B-4 says a missing attestation should not
   block use, and Fathom keeps no vendor list.
4. **User verification is preferred and recorded, not required.** The UV flag is read and kept on
   the sign-in's sealed entry (`passkey_user_verified`). The password is already the first factor,
   so a passkey without UV is still a second, phishing-resistant factor.
5. **The sign-in challenge is derived, not stored.** The assertion signs
   `H(LP("fathom/webauthn/signin/v1") ‖ LP(session challenge))`, so it is spent with the sign-in
   nonce, bound to the fresh session key, and needs no table of its own. Registration challenges
   are 32 random bytes in `passkey_challenges`, bound to the session that asked, live 300 seconds,
   spent once even when the ceremony fails.
6. **The probe lists passkey ids only after the password has verified**, as a second line of the
   `second factor needed` answer. A wrong password learns nothing about passkeys.
7. **A signature counter that does not move forward is refused** when the authenticator counts
   (§7.2's counter step); a zero counter that stays zero is the synced-passkey case and is allowed.
8. **Scope comes from `FATHOM_PUBLIC_URL`.** The origin is its scheme, host and port (default port
   dropped, host lower-cased); the RP ID is its host. An IP address is refused (an RP ID must be a
   domain), and `http` is allowed only for `localhost`. Unset or invalid, passkeys are off and the
   server says so at startup. A stored passkey whose RP ID is not the current one is refused, so
   moving the address retires them in practice.
9. **Rows are sealed and never deleted.** `account_passkeys` holds a public key, the owner's name
   for it, the flags, the counter and the times, sealed with `authority::row_seal` under the site
   row key, so a key swapped in the table does not verify. Adding and removing are `passkey_added`
   and `passkey_removed` entries on the site chain. At most ten live passkeys per account.
10. **`recover-operator` retires every passkey of the account** with its app code, sealed against
    the recovery's own entry (ADR-0055 decision 8). Adding a passkey and a recovery take the same
    advisory lock, so one in flight cannot survive the other.
11. **A passkey answers the sign-in, and nothing after it.** Only a typed code mints the grace
    token and the freshness that the console's Site step and the re-authentication routes accept.
    So the Site step and re-authentication still take the app code. Found by the attack round
    (2026-12-11): before this, a passkey sign-in opened the Site step with no code.

## Not in this decision

- Passkeys at the re-authentication routes and at the operator console's Site step: those still
  take the app code only (decision 11).
- Known limit, shared with every sealed row: someone who can write the database and holds an old
  copy of a retired passkey's row can restore it. They still need the password and that device.
- A passkey as the only sign-in (passwordless), and discoverable-credential sign-in with no
  address typed.
- RS256 (-257), and so some older TPM-backed Windows Hello credentials (§15.4).
