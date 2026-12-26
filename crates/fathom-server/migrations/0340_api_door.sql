-- 0340 -- the API door on the signed AI keys (ADR-0116).
--
-- `/api/v1` is the documented, versioned face of the key system: the same signed keys, the same folder
-- scopes, tiers, hides and limits, read plus change-as-proposal. This migration adds only what separates the
-- two doors:
--
--   * ai_keys.audience: which door a key opens, `ai` (the default; every key that exists) and/or `api`.
--     Chosen when the key is made, never changed after. It is in the key's sealed state only when it is not the
--     default, and verification recomputes the seal from the stored value, so a SQL edit from {ai} to {ai,api}
--     fails the seal and the key is refused.
--   * ai_policies.api_allowed (default off, sealed) and api_per_day (a per-key daily ceiling the organisation
--     may only lower): the organisation's own switch, so turning AI on never turns scripts on.
--   * ai_site_switch.api_allowed (default off, sealed): the operator's switch for the whole server.
--   * ai_key_use.api_requests: the day's count of API calls per key, beside the AI door's `requests`. It is what
--     the per-key and organisation-wide daily ceilings are read from, so they hold across restarts and across
--     server processes.
ALTER TABLE ai_keys
    ADD COLUMN IF NOT EXISTS audience text[] NOT NULL DEFAULT '{ai}'
    CHECK (audience <@ ARRAY['ai', 'api']::text[] AND cardinality(audience) >= 1);

ALTER TABLE ai_policies
    ADD COLUMN IF NOT EXISTS api_allowed boolean NOT NULL DEFAULT false,
    ADD COLUMN IF NOT EXISTS api_per_day integer NOT NULL DEFAULT 20000
        CHECK (api_per_day BETWEEN 1 AND 20000);

ALTER TABLE ai_site_switch
    ADD COLUMN IF NOT EXISTS api_allowed boolean NOT NULL DEFAULT false;

ALTER TABLE ai_key_use
    ADD COLUMN IF NOT EXISTS api_requests integer NOT NULL DEFAULT 0 CHECK (api_requests >= 0);
CREATE INDEX IF NOT EXISTS ai_key_use_org_day_idx ON ai_key_use (organisation_id, day);
