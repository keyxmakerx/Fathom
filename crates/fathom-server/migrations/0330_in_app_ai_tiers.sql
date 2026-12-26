-- 0330 -- which tiers Fathom's own AI may read, per organisation (ADR-0109 step 5).
--
-- Fathom's own AI always reads the layout tier. A Steward may also let it read the addresses tier and the
-- notes tier, within the organisation's ceiling (the most any AI may see here). The choice lives on the
-- organisation's sealed AI policy row, so a change made behind the application's back fails the seal and
-- reads as the policy being unverifiable, never as a wider reading. Empty (the default) is layout alone.
-- Each change is filed on the organisation chain (`in_app_ai_tiers_changed`, added to the list of entry types
-- in 0334, the highest entry-type file): who, and which tiers.
ALTER TABLE ai_policies
    ADD COLUMN IF NOT EXISTS in_app_tiers text[] NOT NULL DEFAULT '{}'
    CHECK (in_app_tiers <@ ARRAY['addresses', 'notes']::text[]);
