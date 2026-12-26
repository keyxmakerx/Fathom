# ADR-0116: a documented, versioned API on the signed keys

Status: accepted 2026-12-26 (Key Maker approved option A; the director's four points are applied below). Held until the beta.

## Decision
`/api/v1/` is a second, documented door onto the allowlist the AI door already serves. Reads, plus changes as proposals a person accepts. No direct write, no webhooks, no bearer tokens.

Routes (all `GET` unless noted): `server` and `openapi.json` (no key), `whoami`, `designs`, `designs/{d}`, `designs/{d}/recommendations` (also `POST`), `designs/{d}/changes` (`POST`), `ip-plan`, `ip-plan/{kind}`, `ip-plan/ideas` (also `POST`), `ip-plan/ideas/batch` (`POST`), `work`, `work/{id}`. Not in v1: order jobs, firmware, the vault, anything a connector tool does that is not listed.

## 1. One allowlist
Each handler is the function the AI door calls (`ai_reading`, `ai_designs`, `ai_ipam`, recommend and change, `ai_my_work`). There is no API-side field list, so every hide holds by construction: folders and designs kept from AI, kept-from-AI kinds, the tiers, the order-job gate, the strict text check. The IP plan needs the addresses tier; work shows only what is assigned to the key's person. Tests: `a_key_opens_only_the_doors…`, `the_api_shows_no_more_than_the_ai_door_does`, `the_openapi_description_matches_the_routes` (in `tests/ai_access.rs`).

## 2. Doors and audience
`ai_keys.audience text[]` (`ai`, `api`; migration 0340; default `{ai}`). The door is decided by the signed path: `/api/v1` is the API door, anything else the AI door. A key opens a door only if its audience names it; connector keys are `ai` only. A person chooses the audience when making a key and it is on the organisation chain with the key. The audience is in the sealed state only when it is not the default, and verification always recomputes the seal from what is stored now, so a SQL edit of `{ai}` to `{ai,api}` fails the seal and the key is refused at both doors (`a_sql_edit_that_adds_the_api_door…`). No existing key gains `api`.

The API has its own switches, both off by default and separate from AI: `ai_site_switch.api_allowed` (Admin › AI, operator, site chain) and `ai_policies.api_allowed` (Steward, sealed, organisation chain). Turning AI on never turns the API on; turning the API on never turns AI on. Both are read at every request, so off applies at the next one.

## 3. Versioning
The version is in the path. In v1 fields and endpoints are only added; nothing is removed, renamed or changes meaning; clients ignore unknown fields; enum-like strings may gain values. A breaking change is `/api/v2`, with v1 kept at least 12 months and marked `Deprecation` and `Sunset`. Every `/api/v1` response carries `X-Fathom-Api-Version: 1`.

## 4. The description
`crates/fathom-server/api-openapi-v1.json` (OpenAPI 3.1, JSON so no new crate) is the contract and is served at `GET /api/v1/openapi.json`. A test fails when a described path or method is not routed, and when a verb the API never has (delete, replace) is. Signing is in `docs/API.md`; `fathom-ai.mjs get|post` signs `/api/v1` paths too.

## 5. Limits
Per key and process-independent: 120 requests per 120 seconds as for the AI door (counted in the database). New, API door only: a per-key daily count and an organisation-wide daily count, both in `ai_key_use.api_requests` (the database, UTC day). Because they are in the database they survive a restart and hold across several server processes; an in-memory budget would reset on restart. Defaults: 20,000 a key (`FATHOM_API_KEY_DAILY`, at most 20,000; the Steward may lower it for the organisation, `apiPerDay`, 1 to 20,000) and 100,000 for the organisation (`FATHOM_API_ORG_DAILY`). A refused request is rolled back, so it is not counted. Answered `429` with `Retry-After`.

## 6. Security
Signed requests only. A proposal goes through the existing change path (`validate_payload`, the redaction gate), and a person accepts it. Nothing here writes a design. Needs the security review before it merges.

## Not decided
Bearer tokens, webhooks and direct writes would each need their own ADR.
