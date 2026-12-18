-- 0125 -- Wi-Fi networks join the estate index (MOD-10; the IP plan's Wi-Fi tab).
--
-- One more value of `kind` in the clear: `wifi`, a row for each Wi-Fi network in a design. As
-- with every other row (0058, 0064) its contents stay sealed under the estate index key
-- (`src/estate_wifi.rs`): the SSID, the VLAN, the bands, the security mode and the names of the
-- access points that broadcast it are in the sealed row and the keyed-hash terms, never in the
-- clear. There is no passphrase to index: the schema has no such field (ADR-0042).
--
-- Only the CHECK is replaced; it reads no table, so row-level security does not come into it
-- (conventions invariant 11). Designs saved before this migration have no Wi-Fi networks to
-- index (they arrived with schema 0.44), and each design's rows are rebuilt at its next save.

ALTER TABLE estate_rows DROP CONSTRAINT IF EXISTS estate_rows_kind_check;
ALTER TABLE estate_rows ADD CONSTRAINT estate_rows_kind_check
    CHECK (kind IN ('device', 'card', 'optic', 'power_supply', 'spare', 'plan', 'issue', 'wifi'));
