-- 0139 -- a folder's hard stop on clashing work, and change freezes (ADR-0107 §2, §3; issues
-- #315, #316). Numbered 0139: the director gave this work 0139 to 0141.
--
-- Both are rows of `plan_rules` (0072), so they sit in the authority head's digest and are
-- judged at their chain position like the approval rule. `kind` says which:
--   `approval`   0072's rule: plans here must be approved before they start.
--   `clash_stop` plans here may not start while they clash with other open work.
--   `freeze`     no plan here may start between `freeze_from` and `freeze_to` (unix seconds,
--                set in the zone `freeze_zone`). `required` false with `freeze_of` ends one early.
-- A freeze's reason is the Steward's words about the network: under the organisation content
-- key, as an emergency start's reason is. The signature covers the words. Rows signed before
-- this migration are `approval` and keep their bytes.
--
-- The chain entry type stays `plan_rule_set` (its metadata names the kind), so the entry type
-- list is unchanged.

ALTER TABLE plan_rules
    ADD COLUMN IF NOT EXISTS kind         text    NOT NULL DEFAULT 'approval',
    ADD COLUMN IF NOT EXISTS freeze_from  bigint  NULL,
    ADD COLUMN IF NOT EXISTS freeze_to    bigint  NULL,
    ADD COLUMN IF NOT EXISTS freeze_zone  text    NULL,
    ADD COLUMN IF NOT EXISTS freeze_of    text    NULL,
    ADD COLUMN IF NOT EXISTS reason_ct    bytea   NULL,
    ADD COLUMN IF NOT EXISTS reason_nonce bytea   NULL,
    ADD COLUMN IF NOT EXISTS key_epoch    integer NULL;

ALTER TABLE plan_rules DROP CONSTRAINT IF EXISTS plan_rules_kind_shape;
ALTER TABLE plan_rules ADD CONSTRAINT plan_rules_kind_shape CHECK (
    (kind IN ('approval', 'clash_stop')
        AND freeze_from IS NULL AND freeze_to IS NULL AND freeze_zone IS NULL
        AND freeze_of IS NULL AND reason_ct IS NULL AND reason_nonce IS NULL
        AND key_epoch IS NULL)
    OR (kind = 'freeze' AND required
        AND freeze_from IS NOT NULL AND freeze_to > freeze_from
        AND char_length(freeze_zone) BETWEEN 1 AND 64
        AND freeze_of IS NULL
        AND reason_ct IS NOT NULL AND octet_length(reason_nonce) = 12 AND key_epoch >= 1)
    OR (kind = 'freeze' AND NOT required
        AND freeze_from IS NULL AND freeze_to IS NULL AND freeze_zone IS NULL
        AND char_length(freeze_of) = 26
        AND reason_ct IS NULL AND reason_nonce IS NULL AND key_epoch IS NULL)
);
