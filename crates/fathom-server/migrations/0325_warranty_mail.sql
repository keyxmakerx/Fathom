-- 0325 -- "A warranty is ending" by mail (ADR-0110).
--
-- The notice kind `warranty_ending` joins the kinds a person chooses for (`mail_choices`, the
-- one CHECK that lists them: `mail_waiting.kind` is free text and `mail_outbox.kind` says
-- `notice`), and `mail_organisations` gains `warranty_checked_on`: the day the warranty pass
-- last ran for the organisation. **It is not a warranty date.** Warranty dates exist only in
-- the sealed bodies of the estate index.
--
-- Both tables keep their grants and forced row-level security from 0136. Nothing here reads a
-- row, so invariant 11 does not arise.

ALTER TABLE mail_choices DROP CONSTRAINT IF EXISTS mail_choices_kind_check;
ALTER TABLE mail_choices ADD CONSTRAINT mail_choices_kind_check
    CHECK (kind IN ('work_assigned', 'work_differently', 'work_started', 'work_done',
                    'work_due', 'order_placed', 'order_done', 'warranty_ending'));

ALTER TABLE mail_organisations ADD COLUMN IF NOT EXISTS warranty_checked_on date NULL;

COMMENT ON COLUMN mail_organisations.warranty_checked_on IS
    'The day the warranty pass last ran for the organisation. Not a warranty date.';
