-- ---------------------------------------------------------------------------
-- 0310: an AI's note on an order job (ADR-0086 decision 1 and 5, ADR-0109's sibling
-- work; sign-off ai-drafts-2, order mode A: words first).
--
-- An AI connection may leave a few words on an order job its person has picked up. It never
-- moves the job: a note is read by the person and dismissed. What the AI wrote is ONE blob
-- sealed under the organisation content key, bound to tenant, id, order, job, key, owner and
-- epoch; a dismissal seals it over with nothing, so it is not kept once nobody wants it.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS ai_order_notes (
    organisation_id text        NOT NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    id              text        NOT NULL CHECK (char_length(id) = 26),
    order_id        text        NOT NULL,
    job_id          text        NOT NULL CHECK (char_length(job_id) BETWEEN 1 AND 80),
    key_id          text        NOT NULL REFERENCES ai_keys(id) ON DELETE RESTRICT,
    owner           text        NOT NULL REFERENCES accounts(id),
    created_at      timestamptz NOT NULL DEFAULT now(),
    state           text        NOT NULL DEFAULT 'open'
                    CHECK (state IN ('open', 'dismissed')),
    decided_by      text        REFERENCES accounts(id),
    decided_at      timestamptz,
    version         bigint      NOT NULL DEFAULT 1 CHECK (version >= 1),
    ciphertext      bytea       NOT NULL,
    nonce           bytea       NOT NULL CHECK (octet_length(nonce) = 12),
    key_epoch       integer     NOT NULL CHECK (key_epoch >= 1),
    PRIMARY KEY (organisation_id, id),
    FOREIGN KEY (organisation_id, order_id) REFERENCES orders (organisation_id, id)
        ON DELETE RESTRICT,
    CHECK ((state = 'open') = (decided_by IS NULL AND decided_at IS NULL))
);

CREATE INDEX IF NOT EXISTS ai_order_notes_order_idx
    ON ai_order_notes (organisation_id, order_id, state, created_at);

ALTER TABLE ai_order_notes ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_order_notes FORCE  ROW LEVEL SECURITY;

REVOKE DELETE, UPDATE ON ai_order_notes FROM fathom_app;
GRANT UPDATE (state, decided_by, decided_at, version, ciphertext, nonce, key_epoch)
    ON ai_order_notes TO fathom_app;

CREATE POLICY ai_order_notes_readable ON ai_order_notes
    FOR SELECT USING (organisation_id = current_setting('app.tenant_id', true));
CREATE POLICY ai_order_notes_insertable ON ai_order_notes
    FOR INSERT WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                       AND owner = current_setting('app.account_id', true));
CREATE POLICY ai_order_notes_updatable ON ai_order_notes
    FOR UPDATE USING (organisation_id = current_setting('app.tenant_id', true))
            WITH CHECK (organisation_id = current_setting('app.tenant_id', true)
                    AND (decided_by IS NULL
                         OR decided_by = current_setting('app.account_id', true)));
