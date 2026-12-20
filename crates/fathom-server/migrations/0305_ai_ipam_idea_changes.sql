-- 0305 -- An AI's ideas for the IP plan can change or release a record, not only add one
-- (sign-off ai-ip-plan, look A, approved 2026-12-20).
--
-- Numbered 0305: the director gave 0304 to the AI drafts thread.
--
-- One idea model, one table. `action` says what accepting does: `add` makes the record (every
-- idea before this one), `change` rewrites some of one record's fields, `release` deletes one.
-- A change or release names its record and the version the AI read it at; accepting checks the
-- record is still at that version, and an idea against a record that moved on is stale and is
-- never applied. The ids and the version are plain, like the kind and the folder; what the AI
-- said (the fields it changes, what the record held when it looked, the reason and the group an
-- idea was sent with) is still ONE sealed blob. Existing rows are adds.

ALTER TABLE ai_ipam_ideas
    ADD COLUMN IF NOT EXISTS action text NOT NULL DEFAULT 'add'
        CHECK (action IN ('add', 'change', 'release')),
    ADD COLUMN IF NOT EXISTS target_id text
        CHECK (target_id IS NULL OR char_length(target_id) = 26),
    ADD COLUMN IF NOT EXISTS target_version bigint
        CHECK (target_version IS NULL OR target_version >= 1);

ALTER TABLE ai_ipam_ideas
    ADD CONSTRAINT ai_ipam_ideas_action_target
        CHECK ((action = 'add') = (target_id IS NULL AND target_version IS NULL));
