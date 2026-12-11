-- 0220 -- reading a Proxmox node over its API (ADR-0095; sign-off d57, Key Maker, 11 December
-- 2026). Numbers 0220-0229 were given to this build by the director.
--
-- A. CERTIFICATES beside engine ids and host keys. A Proxmox node's TLS certificate is confirmed
--   before any token is sent, exactly as an SSH host key is (0077 A): typed last 8 hex digits for
--   one node, or a Steward's batch for a range; a changed certificate stops every read until it is
--   confirmed on its own. A Proxmox row's `address_mac` is an HMAC of `proxmox|<address>` under
--   the same key, so it never collides with the SNMP or SSH row for the same address.
--
-- B. A PROXMOX READING. `device_readings.kind` gains `proxmox`: the cluster, its nodes' networks
--   and its guests, field by field from the reader's own list, checked again by the gate here,
--   sealed as 0073 B seals the rest and kept as the newest ten.
--
-- No new entry type: a certificate's approval files `device_read_engine_approved` with
-- `protocol: "proxmox"`, and a read files `device_read_done` with kind `proxmox`. Nothing here
-- reads an existing row, so forced row-level security does not touch it (invariant 11).

ALTER TABLE device_read_engines
    DROP CONSTRAINT IF EXISTS device_read_engines_protocol_check;

ALTER TABLE device_read_engines
    ADD CONSTRAINT device_read_engines_protocol_check
        CHECK (protocol IN ('snmp', 'ssh', 'proxmox'));

ALTER TABLE device_readings
    DROP CONSTRAINT IF EXISTS device_readings_kind_check;

ALTER TABLE device_readings
    ADD CONSTRAINT device_readings_kind_check
        CHECK (kind IN ('device', 'macarp', 'config', 'proxmox'));
