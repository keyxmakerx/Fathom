-- 0210 -- The estate overview and connection points (ADR-0095 decisions 7 to 11; sign-off d44,
-- 2026-12-11). Numbered 0210: the director gave this build 0210 to 0219.
--
-- **A folder's spot on its parent's stop.** `map_x` and `map_y` say where a Steward put the
-- folder's box on the stop above it (a site on Every site, a building on its site, a closet on
-- its building), in the stop's own pixels. Both or neither: NULL means never placed, and the box
-- sits in the next free cell of a grid. PLAINTEXT, like `display_name` and `place_role` beside
-- them (0050): the shape of the tree, not what is in it.
--
-- **The hub that serves a customer.** `served_by` names the hub a Customer folder folds behind.
-- Only a site or building may name one, and only while it is a customer; the server also checks
-- the hub is a hub in the same organisation. Deleting the hub clears the name, not the customer.
--
-- **Connection points in the estate index.** A port where one network meets another becomes a row
-- of its own, kind `connection`, sealed like every other row (ADR-0079 decision 3). Only the kind
-- is new in the clear.
--
-- **Every design is indexed again.** The estate index rebuilds a design whose `estate_built`
-- version is behind the design, a few per search (`estate_routes::catch_up`). Removing the rows
-- makes every design behind, so connection rows fill in without anyone saving. `estate_built` is
-- under FORCE ROW LEVEL SECURITY and a migration runs with no tenant, so a plain DELETE would
-- remove nothing and report success (conventions, invariant 11). THE `NO FORCE` / `FORCE` PAIR
-- BELOW IS LOAD-BEARING; do not tidy it away.

ALTER TABLE scopes ADD COLUMN IF NOT EXISTS map_x integer;
ALTER TABLE scopes ADD COLUMN IF NOT EXISTS map_y integer;
ALTER TABLE scopes ADD COLUMN IF NOT EXISTS served_by text;

ALTER TABLE scopes DROP CONSTRAINT IF EXISTS scopes_map_spot_check;
ALTER TABLE scopes ADD CONSTRAINT scopes_map_spot_check CHECK (
    (map_x IS NULL) = (map_y IS NULL)
    AND (map_x IS NULL OR (map_x BETWEEN -100000 AND 100000 AND map_y BETWEEN -100000 AND 100000))
);

ALTER TABLE scopes DROP CONSTRAINT IF EXISTS scopes_served_by_check;
ALTER TABLE scopes ADD CONSTRAINT scopes_served_by_check CHECK (
    served_by IS NULL
    OR (kind IN ('network', 'building') AND place_role = 'customer' AND served_by <> id)
);

ALTER TABLE scopes DROP CONSTRAINT IF EXISTS scopes_served_by_fkey;
ALTER TABLE scopes ADD CONSTRAINT scopes_served_by_fkey
    FOREIGN KEY (served_by, organisation_id) REFERENCES scopes (id, organisation_id)
    ON DELETE SET NULL (served_by);

ALTER TABLE estate_rows DROP CONSTRAINT IF EXISTS estate_rows_kind_check;
ALTER TABLE estate_rows ADD CONSTRAINT estate_rows_kind_check
    CHECK (kind IN ('device', 'card', 'optic', 'power_supply', 'spare', 'plan', 'issue', 'wifi', 'connection'));

ALTER TABLE estate_built NO FORCE ROW LEVEL SECURITY;
DELETE FROM estate_built;
ALTER TABLE estate_built FORCE ROW LEVEL SECURITY;
