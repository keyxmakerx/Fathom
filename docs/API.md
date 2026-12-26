# The Fathom API (v1)

Read what a key may read, and send ideas and changes a person accepts. It is the same signed key, folders, levels, hides and limits as the AI connection, on a second door. Nothing here changes a design by itself, and passwords, device secrets and the vault are never in a reading.

The description is `crates/fathom-server/api-openapi-v1.json`, also served at `GET /api/v1/openapi.json` (no key needed). `GET /api/v1/server` says which server and version you are talking to.

## Getting a key
A Steward turns the API on for the organisation (Organisation › AI rules) and the server's operator turns it on for the server (Admin › AI); both are off until then. Then, in *Connect an AI app*, make a key and tick **API**. A key made for AI only is refused at `/api/v1`, and an API key is refused at `/ai/v1` and `/mcp`.

## Quick start
`client/public/fathom-ai.mjs` (Node 20+, no dependencies) makes the key and signs requests:

    node fathom-ai.mjs pair https://fathom.example.org
    node fathom-ai.mjs get /api/v1/designs
    node fathom-ai.mjs post /api/v1/designs/<id>/recommendations idea.json

## Signing
Every request carries four headers: `Fathom-AI-Key` (the key id), `Fathom-AI-Time` (unix seconds), `Fathom-AI-Nonce` (32 random bytes, hex, never reused) and `Fathom-AI-Signature` (hex). The signature is over

    LP("fathom/ai/req/v1") ‖ LP(deployment) ‖ LP(key id) ‖ LP(method) ‖ LP(path and query)
      ‖ LP(SHA-256(body)) ‖ LP(nonce) ‖ u64le(time)

where `LP(x)` is the length of `x` as 4 bytes little-endian, then `x`. The deployment id is from `GET /api/v1/server`. The signing code in `fathom-ai.mjs` is the worked example.

## Limits
120 requests per 120 seconds per key, then a daily count per key and per person across all their keys (20,000 by default; a Steward may lower it) and for the organisation (100,000). Over a limit: `429`; for a daily one `Retry-After` is the seconds until midnight UTC. A failed request counts; a refused one does not. Order jobs are not in v1.

## Versions
The version is in the path and in `X-Fathom-API-Version`. Within v1 things are only added: ignore fields you do not know. A breaking change is `/api/v2`; v1 stays at least 12 months with `Deprecation` and `Sunset` headers. See ADR-0116.
