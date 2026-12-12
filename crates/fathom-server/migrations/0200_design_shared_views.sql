-- 0200 -- Views shared with one design (sign-off d48, "Yours, with Share with this design").
--
-- Correction to 0105's header: `shared_views.design_id` is now written. A row with a design is a
-- view shared with that design only: listed to whoever may read the design, made by whoever may
-- draw on it, and changed by its maker (while they still draw on it) or a Steward
-- (`src/shared_views.rs` decides). Its sealed blob binds the design id in its associated data, so
-- moving a row between designs, or to the organisation's list, makes it unreadable. The
-- organisation's list still reads only rows without a design.
--
-- This index serves a design's list. No table, column, policy or entry type changes.

CREATE INDEX IF NOT EXISTS shared_views_by_design
    ON shared_views (organisation_id, design_id)
    WHERE design_id IS NOT NULL;
