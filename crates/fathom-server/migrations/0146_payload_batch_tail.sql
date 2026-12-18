-- 0146 -- each saved version names the last batch it carries (#140).
--
-- History tells what a save changed by the batches between this save's tail and the one before
-- it, read off the design the browser already has open, so a version is downloaded only when
-- someone picks it. A batch id is an opaque ULID, the same thing `design_change.batch_id` keeps in
-- the clear (0034); it says nothing of what the batch did. NULL for every version saved before
-- this, which History reads the old way.
--
-- Nothing here reads a table, so invariant 11 does not arise.

ALTER TABLE design_payload ADD COLUMN batch_tail text;
ALTER TABLE design_payload ADD CONSTRAINT design_payload_batch_tail_is_a_ulid
    CHECK (batch_tail IS NULL OR batch_tail ~ '^[0-9A-HJKMNP-TV-Z]{26}$');
