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
and read date for each, in `/mnt/project-files/briefs/in-app-ai-provider-and-client.md` (2026-12-22); where that note says
*not established*, it still is. Every claim about a model provider's retention, training,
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
  - **Plain HTTP** (the director's default pick, on the owner's next card): allowed only for a host the operator lists
    with an explicit `http://` prefix. The admin screen and the banner then say "not encrypted". It is never offered
    for a public host.
  - **A key is optional**, for the compatible kind only. Every other provider needs one.
  - The admin picks from the operator's listed hosts but cannot add a private one; a tenant never can. The banner
    names the host, not just a vendor.
  - Servers known to speak the OpenAI chat-completions shape (looked up 2026-12-22; see the note): Ollama, vLLM, the
    llama.cpp server and LM Studio. Each is a plain HTTP server on a local port by default, which is why plain HTTP and
    the private-host list matter.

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
