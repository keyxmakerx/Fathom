-- 0309 -- index a drawn range as every address in it.
--
-- `estate_addresses` (0308) held only the two ends of a range longer than 1,024 addresses, so an
-- address inside one was not seen as drawn. A range is now stored as the address blocks that make
-- it up (`estate::DrawnAddresses`), under a new hash. A design with no row counts as never indexed,
-- so emptying the table has every design indexed again; until then a read looks at the designs
-- themselves (`device_reading::withhold_range_login`).
TRUNCATE estate_addresses;
