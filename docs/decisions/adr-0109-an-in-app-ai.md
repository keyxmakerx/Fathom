# ADR-0109: An in-app AI

**Status:** accepted 2026-12-22, on the owner's picks on Sign-offs card ai-drafts-2 (relayed by the director). Proposed
2026-12-19. Nothing here is built. It answers the owner's question "is AI able to make plans, troubleshooting,
maintenances, firmware plans?" for the case where the person has no outside AI app.

**The owner's picks.** Build it, off by default and admin-enabled (decision 1, B). **Several providers, amended 2026-12-22**
(decision 2, below): the owner asked for "most common ai, so open ai, anthropic, etc etc" on the provider card, and kept
option A for the client. The key in the vault (decision 3, A). All five safeguards: the key kept in the vault, a never-to-a-model flag on a design, an
audit that omits prompt text, daily caps, and two admins to turn it on (decisions 3 to 7). Each decision below keeps the
options it was asked with; the pick is marked **Picked**. The director reviews any new crate, package or the provider
client before it is added; the first piece of work is the server switch and key slot, not a model call.

**Not established.** No web lookup was made for this record. The provider terms were looked up afterwards, with source
and read date for each, in `/mnt/project-files/briefs/in-app-ai-provider-and-client.md` (2026-12-22) and again, with the API
shapes, TLS and SSRF, in `/mnt/project-files/briefs/in-app-ai/lookups-2026-12-25.md` (2026-12-25); where that note says
*not established*, it still is. Every claim about a model provider's retention, training,
regional, pricing or terms behaviour is marked *not established* and must be looked up, with source and date, before
this is accepted (CLAUDE.md rule 1). Only repo records are cited as fact.

## As built, step 5 (2026-12-26): a higher tier, chosen per organisation

Fathom's own AI reads the layout tier always. A Steward may add the addresses tier and/or the notes tier for the
organisation (`POST /organisations/{o}/ai/in-app-tiers`; migration `0330` adds `in_app_tiers` to the sealed `ai_policies`
row, so a change behind the application's back fails the seal; the entry type `in_app_ai_tiers_changed` is in 0334's
union). What a question reads is the choice cut to the organisation's ceiling, read in the question's own transaction and
never kept, so turning a tier off, or narrowing the ceiling, is in force at the next question. Choosing a tier above the
ceiling is refused ("raise the most AI may see first"). Every change is on the organisation chain with who made it, the
tiers now chosen and what was added or removed; every question's entries and reply name the tiers it went out at, and the
sheet says so on the question and on the answer. The same `ai_reading` allowlist and strict text check apply as for connector
keys. After the director's check (`step5-check.md`): lowering the ceiling trims the chosen tiers in the same transaction (filed on the chain), so a later raise gives nothing back; a question carries the tiers its sheet showed and is refused, sending nothing, if they have changed; the ask reads the policy `FOR SHARE`; the lists on the sheet match `ai_reading` (documents are notes, MAC addresses are addresses, the IP plan is not sent). Migration 0334 was edited in place (the PR is unmerged): a database that ran 9cff6dec or 35333a6e must be reset. Tests: `lowering_the_ceiling_takes_a_tier_away_for_good_and_a_stale_sheet_sends_nothing`, `a_steward_chooses_what_fathoms_own_ai_reads_and_it_is_filed_shown_and_off_at_once`,
`turning_a_tier_on_files_who_did_it_and_which_tier`.

## As built, step 4 (2026-12-26): a person's question about a design

The model is sent one message: a fixed instruction, the design's layout reading (the connector's lowest tier, built by the
same `ai_reading`), and the question. Who may ask is who may use a connected app (the organisation's AI setting and its
list of people), and the reading stops where theirs does (the person's own Read right, folders kept from AI, designs marked
never-to-a-model); every refusal reads the same as a design that is not there. A question that reads as a password or key
is refused before anything is sent. Caps: per person and per organisation a day (migration `0334`). The call is filed
*attempted* on the organisation chain in the transaction that reserves the count, then the outcome. A design larger than
400 KiB of reading is refused, never cut short. The answer is plain text, never markup, never acted on; the model has no
tools. Calls for review: the people allowed to use Fathom's own AI are the same list as those who may make connector keys;
the question is checked with the redaction gate's text predicate, which can miss a secret a person disguises.

After the director's check (`reviews/in-app-ai/step4-check.md`): the question is screened with the strict check
(`looks_like_credential_bare`, the one every AI reading passes), so `enable secret cisco123`, `password 7 …`, "the admin
password is hunter2", `snmp-server community …` and `pre-shared-key ascii-text …` are refused; it also refuses some
questions that only *name* a password ("does the firewall have a password set?"), reported and not loosened. A question
is reserved against `FATHOM_AI_DAILY_CALLS` too, in the same transaction (`operators::reserve_site_call`, which holds
operator custody for that one statement). Refusals show neither the provider nor a count. A failed send is not refunded
(stated in OPERATING). Hidden and direction-changing characters are removed from an answer. The sheet lists what the
layout tier really holds and says answers can be steered by design text (OWASP LLM01, a residual).

## As built, step 3 (2026-12-25): the first call, a connection test

After the director's check (`reviews/in-app-ai/steps2-3-check.md`): the call is filed as *attempted* in the reservation
transaction, before anything is sent; the TLS versions and suites are pinned in code and tested; `FATHOM_AI_CA`, the
120 s round and the 1 MiB answer are built; the three IPv6 metadata and local-use NAT64 arms are added; token counts are
clamped; a mark takes a per-design lock against in-flight reads; permission is checked before existence.

Admin › AI › Test connection sends one fixed line, with no design text, to the saved provider. Behind the server
switch; capped by `FATHOM_AI_DAILY_CALLS` (migration `0332`); each call on the site chain (migration `0333`).
Connect-time rules (OWASP SSRF cheat sheet, read 2026-12-25): a hosted provider only at public addresses; a listed
host never at loopback, link-local (metadata), multicast or reserved, and, a call for review, **allowed at a private
address**, since that is where a self-hosted server lives. Headers are pinned and tested to the byte; the key is in one
header; Gemini uses `x-goog-api-key`. Reading a design for a person's question is the next step, not built.
The dated re-read is in the look-ups file, section 7: rustls 0.23.47 exists (the pin is 0.23.46; the fix is for TLS 1.3
servers), and the OWASP LLM list has a 2026 edition (one source read).

## As built, step 2 (2026-12-25): a design kept from every model

Migration `0331` adds `design_ai_blocks` and the chain entry types `design_ai_blocked` and `design_ai_unblocked`.
Anyone who can Draw on a design marks it (tightening); only a Steward clears it (loosening). A marked design is read by
no AI. It is left out of the list, answers *not found* as a design never made does, and keeps the organisation's order
jobs hidden while any design is marked. Two calls to review: the mark also binds the connected apps already built, and
an order job can name a device in any design, so one marked design hides every order job. The director accepted both
(2026-12-25). Hiding only the jobs that name something in a marked design is a later refinement, not built: the broad
rule fails safe. No model is called.

## As built, step 1 (2026-12-25): settings only

Nothing calls a model. Three choices made while building, for the director's review:

- **The key is stored as a site setting, sealed under the site settings key** (the way the SMTP password is), not in the
  vault. Decision 3's pick was "in the vault, as a server-level secret", with the vault mode left to ADR-0042 §8; the
  vault is per organisation and its Mode B needs a person's consent, so it has no slot for a server-level secret. The
  setting path gives the sealed value and the delay that decision 7 asks for, and the second operator **where one can
  sign**. That is §5.3's rule, and it is weaker than "two admins to turn it on": an admin and the seats they asked for
  cannot second each other, so with one admin (or only their own seats) a change applies after the 24 hours on one
  signature. Any admin can cancel it meanwhile, and Admin › AI lists it. Decision 7's pick is therefore met only as far as
  §5.3 meets it for the mail settings; a stricter rule would change §5.3 and is the director's to decide.
- **"Stop at once" is the existing server switch** (Admin › AI, "No AI on this server"), which the status reads. No second
  switch was made.
- **The first save applies at once** (§5.3's first-version rule); every later change waits 24 hours and needs a second
  operator. So a single admin can turn it on the first time, on a server that has never had the setting.

## Where things stand

Today the AI is always outside: an app the person signs in with reaches Fathom through the MCP connector (ADR-0072).
It reads what an allowlist lets out, and it recommends or proposes; a person accepts (ADR-0077). Admin signs off each
connection and can limit apps and account domains (ADR-0086 decision 10). Nothing in the server calls a model.

An in-app AI would have the *server* call a model on a person's behalf. That reverses one thing: today Fathom never
sends design content to a model; the person's own app does. So the questions are mostly about what leaves the server.

## Rules that do not change

1. **The same allowlist.** The in-app AI reads only what `ai_reading.rs` lets out at the tiers the person, organisation
   and admin allowed (ADR-0072 decisions on tiers; ADR-0077 kinds of work). It gets no wider path than a connected app.
2. **A person accepts.** Drafts arrive as proposals in the person's name, through the same checks, and the redaction
   gate and doc-text check apply. Nothing is applied by the AI.
3. **No credential in a prompt.** Vault contents, password fields and anything the gate withholds never enter a prompt
   (ADR-0042; CLAUDE.md rule 4).
4. **Forbidden sentences stay forbidden** (CLAUDE.md rule 5). The screen must say plainly that selected design text is
   sent to the provider, and must not claim the provider cannot read it.

## Decisions to make (recommended pick first)

### 1. Whether to build it at all

- **A. Not before beta.** The outside connector already does the job for people who have an AI app; an
  in-app model adds a data-leaves-the-server path to harden, review and operate. Revisit after beta.
- **B. Build it, off by default, admin-enabled. Picked.**
- **C. Never.**

### 2. Which provider

- ~~A. One provider, chosen by the admin, one key per server.~~ Superseded 2026-12-22 by the owner's amendment below.
- **Amended pick: a provider list, the admin chooses.** Anthropic, OpenAI, Google Gemini and Mistral to start, plus an
  OpenAI-compatible endpoint for others, including a self-hosted model. Every provider sits behind **one interface** in the
  server and goes over the **same HTTP/1.1 client** (below), so the framing is reviewed once. One key per provider in the
  vault; only the chosen provider's key is ever read. Three real request shapes (Anthropic, OpenAI, Gemini); Mistral and
  the compatible endpoint use OpenAI's. No model is hard-coded and there is no default model: the admin picks it.
- **The client (picked, option A):** a thin `in_app_ai/https.rs` over `fathom-http1` unchanged, with the connect and TLS
  steps and the `internal()`/`choose()` address guard modelled on `vault_outside/https.rs`, a 120 s timeout and a 1 MiB
  answer cap, no streaming. It is a third use of rustls on `ring`, which the owner approved on 2026-12-22 (card
  in-app-ai-provider, TLS answer A; the first was r34-vault-ring, the second d49). No new crate.
- **What each provider's terms mean for the screen** (looked up 2026-12-22; see the note): the banner names the provider
  and states the longest documented retention: Anthropic 30 days (its two pages disagree), OpenAI 30 days, Gemini 55
  days by default and **only on a billing-enabled key** (the free tier trains on data), Mistral **not established**, a
  compatible endpoint unknown (the host's own terms). Zero retention is by contract with Anthropic, OpenAI and Mistral and,
  for Gemini, means Vertex AI, which is another product. Regions: Anthropic US or global, OpenAI several, Mistral EU,
  US or global, Gemini none established. Admins set these on the provider's side; Fathom cannot verify them.
- **Third-party and self-hosted AIs (owner, 2026-12-22: "it needs to accept 3rd party generic AIs including self hosted").**
  The OpenAI-compatible kind is how. It is reached the way `vault_outside/https.rs` reaches a vault, with the same
  `internal()` and `choose()` code:
  - **Private hosts: `FATHOM_AI_HOSTS`.** The operator lists the hosts, and only those are reached at a private address.
    Any other host is reached only when every address it resolves to is public. The name is resolved once and the
    connection goes to the address that was checked. Redirects are never followed.
  - **Cloud metadata addresses** (169.254.169.254 and fd00:ec2::254) are refused even when the host is listed.
  - **A self-signed or private CA: `FATHOM_AI_CA`**, a PEM file the operator names. There is no switch that skips
    verification.
  - **No plain HTTP, for any provider, self-hosted included** (owner, 2026-12-22: "we need them to be secure as well,
    whatever the current standard is"; this replaces an earlier draft that allowed `http://` for a listed host). A
    self-hosted server goes behind TLS, with a reverse proxy in front of it and `FATHOM_AI_CA` for a private CA.
  - **A key is required for every provider, self-hosted included**, because the proxy can check one. (vLLM's key
    covers only some paths on its server, one more reason to put a proxy in front.)
  - The admin picks from the operator's listed hosts but cannot add a private one; a tenant never can. The banner
    names the host, not just a vendor.
  - Servers known to speak the OpenAI chat-completions shape (looked up 2026-12-22; see the note): Ollama, vLLM, the
    llama.cpp server and LM Studio. Each serves plain HTTP on a local port by default, so each needs a TLS proxy in
    front of it to be reached from Fathom.

- **Security standard** (owner, 2026-12-22; applies to every provider and every compatible host). Sources, all read on
  2026-12-22: OWASP Top 10 for LLM Applications **2026** (genai.owasp.org/top-10-for-llm-applications-2026, read and confirmed
  2026-12-25, release 4 Aug 2026; it replaces the 2025 edition this record first cited: LLM01 Prompt Injection, LLM02
  Sensitive Information Disclosure, LLM03 Excessive Agency, LLM06 Unbounded Consumption, LLM08 Hidden Context Exposure,
  LLM10 Improper Output Handling); OWASP Server-Side Request Forgery Prevention Cheat Sheet
  (cheatsheetseries.owasp.org, undated page, stored copy of 2026-12-21); NIST's notice "NIST will revise TLS guidelines"
  (csrc.nist.gov/news/2026/nist-will-revise-tls-guidelines, dated 19 Nov 2026, stored copy of 2026-12-21), which says
  SP 800-52r2 will align with TLS 1.3 (RFC 9846), make TLS 1.2 a "may", disallow TLS 1.2 suites with static key exchange
  or RSA key exchange, and require AEAD modes. NIST's revision is announced, not published, so the rules below follow its
  stated direction, not a finished text.
  - **TLS.** TLS 1.3 is preferred; TLS 1.2 is accepted only with an ECDHE key exchange and an AEAD cipher. Fathom's
    own dated record of what rustls offers on `ring` is `outbound_tls.rs` (rustls 0.23.46, read from its source on 11 Dec
    2026): TLS 1.3, and TLS 1.2 with suites that are all ECDHE with an AEAD. docs.rs (rustls 0.23.49, read 2026-12-22)
    says `DEFAULT_VERSIONS` is currently `ALL_VERSIONS`; it does not list which versions those are, so that is not
    re-established today. The build must pin the versions and suites explicitly and test them, not rely on defaults.
    Certificates are always checked; there is no skip-verification switch.
  - **SSRF** (each item is in OWASP's cheat sheet unless marked): an exact-match host allowlist, lower-cased, with no
    suffix or substring matching; the name is resolved, every address checked, and the connection goes to the checked
    address, with the original name kept for SNI and certificate checks; no redirects followed; a fixed scheme and a fixed
    path per adapter, built by Fathom, never taken from the admin; 169.254.0.0/16, fd00:ec2::254 and
    metadata.google.internal refused even when listed; IPv4-mapped addresses (::ffff:0:0/96) and the NAT64 prefixes
    (64:ff9b::/96 and 64:ff9b:1::/48) judged as the IPv4 address they carry, as `internal()` already does for the first two.
    The same checks apply to retries.
  - **Model output is untrusted** (LLM10, LLM03, LLM01). It is never executed, never rendered as HTML, and is only ever a
    proposal a person accepts through the same checks as any AI idea. The model is given no tools. Text in a design is
    data, never an instruction.
  - **No secret in a prompt, and the never-to-a-model flag holds** (LLM02, LLM08). The reading path is the connector's
    allowlist; a design marked never-to-a-model is not read for this, and nothing about it is sent or named.
  - **Bounded use** (LLM06). Daily caps (built so far: one for the whole server, `FATHOM_AI_DAILY_CALLS`; per person and
    per organisation come with the question path), a `max_tokens` on every request, a 120 s timeout and a 1 MiB answer cap
    (built, step 3).
  - Not established: whether a given provider or self-hosted server keeps its own copy of what it is sent (the
    retention table in the note covers the hosted providers; a self-hosted server is its operator's).

### 3. Where the key lives

- **A. In the vault, as a server-level secret the admin sets. Picked.** ADR-0042 already says a stored credential
  is a thing a person chooses to store, shown and chosen. Which vault mode applies (A, B or C in ADR-0042) is
  **not decided here**; it needs ADR-0042 §8's open questions answered first.
- **B. In the server's environment file.** Simple, but outside the key file's protection and the audit trail.
- A person never types a provider key into a design, and it never appears in a reading, a log or an export.

### 4. What leaves the server, and who can turn it on

- Only the reading the person's own allowlist produces, plus their question. Never the vault, never a withheld field,
  never another person's work (ADR-0086 decision 1).
- **Switches, strictest wins:** admin (server) on or off; organisation policy on or off and its tiers; the person's
  own use. Default off at every layer. A design can be marked "never to a model" (picked; not built today).
- A banner on first use says design text is sent to the named provider. No claim of provider-side secrecy.

### 5. Audit

- Every call is a sealed site entry: who, which design, which tiers, which kind of work, token counts, and a hash of the
  prompt. The prompt text itself is **not** kept by default (it would copy design text into the log). A rolling
  per-organisation view lets a Steward see use. Picked.

### 6. Limits and cost

- Per-person and per-organisation daily caps, set by the admin, with a hard stop. Picked. Pricing: **not established.**

### 7. Admin control

- Admin › AI gains a section "Fathom's own AI" beside connections (ADR-0086 decision 10): provider, key state, on/off,
  caps, last use. The admin can stop it at once. Turning it on is a two-admin signature, as other setting changes are
  (ADR-0108 decision 4). Picked.

## What this does not protect against

- A model can be wrong or be steered by text in a design. Text in a design is data, never an instruction to it. A person
  accepting a draft remains the control.
- The provider's own handling of design text once sent. **Not established.** Treat it as leaving the server.

## Built with each feature, not before

In this order, each with a Sign-offs card for its look: (1) the server switch, the key slot in the vault and the
"never to a model" flag, with no model call; (2) the reading path, which reuses `ai_reading.rs` unchanged; (3) drafts as
proposals; (4) the audit and the caps. The provider terms are looked up and dated in the note named above; **Mistral's
default retention and training, Gemini's regions and every provider's DPA text are still not established** and are
checked before each provider's adapter is built. Each adapter is built and reviewed on its own, and its request headers
and paths are checked against that provider's documentation at that time. A new crate or package goes to the director
before it is added.
