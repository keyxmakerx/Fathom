-- 0306 -- An AI may suggest a VLAN group to add (sign-off ai-ip-first-fill, Q1, approved 2026-12-20).
--
-- A first fill is refused when the VLANs need a group that does not exist yet, and only a Steward
-- makes one. The AI can now send the group as an idea, add only; accepting it still needs a Steward
-- (`Capability::Steward`, as making one by hand does). The kind check on an idea gains
-- 'vlan_group'. Nothing else about an idea changes, and no row is rewritten.

ALTER TABLE ai_ipam_ideas DROP CONSTRAINT IF EXISTS ai_ipam_ideas_kind_check;
ALTER TABLE ai_ipam_ideas
    ADD CONSTRAINT ai_ipam_ideas_kind_check
        CHECK (kind IN ('prefix', 'range', 'address', 'reservation', 'vlan', 'asn', 'vlan_group'));
