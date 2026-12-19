# ADR-0109: An in-app AI

**Status:** proposed 2026-12-19. Nothing here is built. It answers the owner's question "is AI able to make plans,
troubleshooting, maintenances, firmware plans?" for the case where the person has no outside AI app. Decisions wait on
a Sign-offs card.

**Not established.** No web lookup was made for this record. Every claim about a model provider's retention, training,
regional, pricing or terms behaviour is marked *not established* and must be looked up, with source and date, before
this is accepted (CLAUDE.md rule 1). Only repo records are cited as fact.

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

- **A. Not before beta (recommended).** The outside connector already does the job for people who have an AI app; an
  in-app model adds a data-leaves-the-server path to harden, review and operate. Revisit after beta.
- **B. Build it, off by default, admin-enabled.**
- **C. Never.**

### 2. Which provider

- **A. One provider, chosen by the admin, one key per server (recommended if built).** Fewer paths to review.
- **B. Any provider the admin names (self-hosted model allowed).** The self-hosted case keeps text on the operator's
  own network and may be the answer for sites that cannot send design text out. Needs a request-shape adapter per kind.
- Vendor terms, retention and regional processing: **not established.** Look up and date before acceptance.

### 3. Where the key lives

- **A. In the vault, as a server-level secret the admin sets (recommended).** ADR-0042 already says a stored credential
  is a thing a person chooses to store, shown and chosen. Which vault mode applies (A, B or C in ADR-0042) is
  **not decided here**; it needs ADR-0042 §8's open questions answered first.
- **B. In the server's environment file.** Simple, but outside the key file's protection and the audit trail.
- A person never types a provider key into a design, and it never appears in a reading, a log or an export.

### 4. What leaves the server, and who can turn it on

- Only the reading the person's own allowlist produces, plus their question. Never the vault, never a withheld field,
  never another person's work (ADR-0086 decision 1).
- **Switches, strictest wins:** admin (server) on or off; organisation policy on or off and its tiers; the person's
  own use. Default off at every layer. A design can be marked "never to a model" (recommended; not built today).
- A banner on first use says design text is sent to the named provider. No claim of provider-side secrecy.

### 5. Audit

- Every call is a sealed site entry: who, which design, which tiers, which kind of work, token counts, and a hash of the
  prompt. The prompt text itself is **not** kept by default (it would copy design text into the log). A rolling
  per-organisation view lets a Steward see use. Recommended.

### 6. Limits and cost

- Per-person and per-organisation daily caps, set by the admin, with a hard stop. Pricing: **not established.**

### 7. Admin control

- Admin › AI gains a section "Fathom's own AI" beside connections (ADR-0086 decision 10): provider, key state, on/off,
  caps, last use. The admin can stop it at once. Turning it on is a two-admin signature, as other setting changes are
  (ADR-0108 decision 4).

## What this does not protect against

- A model can be wrong or be steered by text in a design. Text in a design is data, never an instruction to it. A person
  accepting a draft remains the control.
- The provider's own handling of design text once sent. **Not established.** Treat it as leaving the server.

## Built with each feature, not before

Nothing until decision 1 is answered. If B is chosen: server-level switch and key slot first, reading path second,
drafts third, each with a Sign-offs card for the look.
