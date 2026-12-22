-- ---------------------------------------------------------------------------
-- 0304: who holds which order job, in the clear (issue #513; the security check on #522).
--
-- An order's state lives in its sealed history, so "which orders does this person still hold a
-- job on" could only be answered by replaying every order they ever touched. This keeps, beside
-- the sealed history, one plain row per job that is ready and picked up: the order, the job's key
-- from its definition and the account that holds it. Those are of the same kind as `orders.status`
-- and `order_events.by_account`, which are already in the clear: who did something, and which
-- order. No field answer, name or note is in it. The server rewrites an order's rows every time it
-- stores the order's standing (open, an act, a rule carried out), so the rows never lag the
-- history; an order stored before this has `holds_indexed = false` until it is next read by an AI
-- or acted on, and is found through its pick-up events until then.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS order_job_holds (
    organisation_id text NOT NULL,
    order_id        text NOT NULL,
    job_id          text NOT NULL CHECK (char_length(job_id) BETWEEN 1 AND 80),
    holder          text NOT NULL REFERENCES accounts(id),
    PRIMARY KEY (organisation_id, order_id, job_id),
    FOREIGN KEY (organisation_id, order_id) REFERENCES orders (organisation_id, id)
        ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS order_job_holds_holder_idx
    ON order_job_holds (organisation_id, holder);

ALTER TABLE order_job_holds ENABLE ROW LEVEL SECURITY;
ALTER TABLE order_job_holds FORCE  ROW LEVEL SECURITY;

CREATE POLICY order_job_holds_tenant ON order_job_holds
    USING (organisation_id = current_setting('app.tenant_id', true))
    WITH CHECK (organisation_id = current_setting('app.tenant_id', true));

ALTER TABLE orders ADD COLUMN IF NOT EXISTS holds_indexed boolean NOT NULL DEFAULT false;
