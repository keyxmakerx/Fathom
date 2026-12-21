-- 0307 -- A firmware fetch URL can be limited to the addresses a maintenance names.
--
-- `allowed_sources` is the list of addresses or ranges a device may fetch from. Empty means any
-- address, which is how every URL issued before this behaved. When it is not empty, a fetch from
-- anywhere else is refused WITHOUT spending the token, in the same guarded UPDATE that spends it,
-- so a wrong address cannot burn a URL and a right one still cannot use it twice.


ALTER TABLE firmware_fetch_tokens
    ADD COLUMN IF NOT EXISTS allowed_sources inet[] NOT NULL DEFAULT '{}'
        CHECK (cardinality(allowed_sources) <= 64);
