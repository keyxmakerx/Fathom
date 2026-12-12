-- 0136 -- notices by mail (ADR-0085 part two, ADR-0106).
--
-- Every table here opens only under `app.mail_custody`, as `mail_outbox` does (0079): the routes
-- that use it check the session first and filter by the caller's own account, or by an
-- organisation they steward.
--
-- Correction to 0079's header: its one policy is FOR ALL, so any code holding mail custody may
-- update or delete outbox rows, not only the worker's 90-day clear-out. Nothing else does.
--
--   `mail_people`        each person's added address (sealed), confirmed or waiting for the link
--                        mailed to it, and when their daily digest goes.
--   `mail_choices`       a person's choice for each notice: at once, in the digest, or off.
--   `mail_waiting`       one sealed line each, held for the next digest.
--   `mail_places`        a keyed hash of each browser and network an account has signed in
--                        from, so a sign-in from a new one is mailed. Not reversible.
--   `mail_organisations` a Steward's switch for work titles in mail, and the day the "due
--                        tomorrow" pass last ran for the organisation.
--
-- Sealed values are under a subkey of the site chain key (`fathom/mail/people/v1`), never in
-- PostgreSQL; the AAD names the row and the part.

-- The outbox gains the new kinds, and the account a notice is for (the hourly cap counts it).
ALTER TABLE mail_outbox DROP CONSTRAINT IF EXISTS mail_outbox_kind_check;
ALTER TABLE mail_outbox ADD CONSTRAINT mail_outbox_kind_check
    CHECK (kind IN ('reset', 'invitation', 'notice', 'security', 'digest', 'confirm'));
ALTER TABLE mail_outbox ADD COLUMN IF NOT EXISTS account_id text NULL
    REFERENCES accounts(id) ON DELETE RESTRICT;
CREATE INDEX IF NOT EXISTS mail_outbox_account_idx
    ON mail_outbox (account_id, created_at) WHERE account_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS mail_people (
    account_id          text        PRIMARY KEY REFERENCES accounts(id) ON DELETE RESTRICT,
    address_ct          bytea       NULL,
    address_nonce       bytea       NULL CHECK (address_nonce IS NULL OR octet_length(address_nonce) = 12),
    confirmed_at        timestamptz NULL,
    pending_ct          bytea       NULL,
    pending_nonce       bytea       NULL CHECK (pending_nonce IS NULL OR octet_length(pending_nonce) = 12),
    pending_token_hash  bytea       NULL CHECK (pending_token_hash IS NULL OR octet_length(pending_token_hash) = 32),
    pending_expires_at  timestamptz NULL,
    pending_sent_at     timestamptz NULL,
    digest_hour         smallint    NOT NULL DEFAULT 7 CHECK (digest_hour BETWEEN 0 AND 23),
    last_digest_at      timestamptz NULL,
    CHECK ((address_ct IS NULL) = (address_nonce IS NULL)
           AND (address_ct IS NULL) = (confirmed_at IS NULL)),
    CHECK ((pending_ct IS NULL) = (pending_nonce IS NULL)
           AND (pending_ct IS NULL) = (pending_token_hash IS NULL)
           AND (pending_ct IS NULL) = (pending_expires_at IS NULL)
           AND (pending_ct IS NULL) = (pending_sent_at IS NULL))
);
CREATE UNIQUE INDEX IF NOT EXISTS mail_people_pending_idx
    ON mail_people (pending_token_hash) WHERE pending_token_hash IS NOT NULL;

CREATE TABLE IF NOT EXISTS mail_choices (
    account_id  text NOT NULL REFERENCES accounts(id) ON DELETE RESTRICT,
    kind        text NOT NULL CHECK (kind IN ('work_assigned', 'work_differently', 'work_started',
                                              'work_done', 'work_due', 'order_placed',
                                              'order_done')),
    how         text NOT NULL CHECK (how IN ('now', 'digest', 'off')),
    PRIMARY KEY (account_id, kind)
);

CREATE TABLE IF NOT EXISTS mail_waiting (
    id               text        PRIMARY KEY CHECK (id ~ '^mw_[0-9A-HJKMNP-TV-Z]{26}$'),
    account_id       text        NOT NULL REFERENCES accounts(id) ON DELETE RESTRICT,
    organisation_id  text        NULL REFERENCES organisations(id) ON DELETE RESTRICT,
    kind             text        NOT NULL CHECK (char_length(kind) <= 40),
    line_ct          bytea       NOT NULL,
    line_nonce       bytea       NOT NULL CHECK (octet_length(line_nonce) = 12),
    created_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS mail_waiting_account_idx ON mail_waiting (account_id, created_at);

CREATE TABLE IF NOT EXISTS mail_places (
    account_id  text        NOT NULL REFERENCES accounts(id) ON DELETE RESTRICT,
    place       bytea       NOT NULL CHECK (octet_length(place) = 32),
    first_seen  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id, place)
);

CREATE TABLE IF NOT EXISTS mail_organisations (
    organisation_id  text        PRIMARY KEY REFERENCES organisations(id) ON DELETE RESTRICT,
    titles           boolean     NOT NULL DEFAULT true,
    due_checked_on   date        NULL,
    changed_by       text        NULL REFERENCES accounts(id) ON DELETE RESTRICT,
    changed_at       timestamptz NULL
);

ALTER TABLE mail_people        ENABLE ROW LEVEL SECURITY;
ALTER TABLE mail_people        FORCE  ROW LEVEL SECURITY;
ALTER TABLE mail_choices       ENABLE ROW LEVEL SECURITY;
ALTER TABLE mail_choices       FORCE  ROW LEVEL SECURITY;
ALTER TABLE mail_waiting       ENABLE ROW LEVEL SECURITY;
ALTER TABLE mail_waiting       FORCE  ROW LEVEL SECURITY;
ALTER TABLE mail_places        ENABLE ROW LEVEL SECURITY;
ALTER TABLE mail_places        FORCE  ROW LEVEL SECURITY;
ALTER TABLE mail_organisations ENABLE ROW LEVEL SECURITY;
ALTER TABLE mail_organisations FORCE  ROW LEVEL SECURITY;

REVOKE TRUNCATE ON mail_people, mail_choices, mail_waiting, mail_places, mail_organisations
    FROM fathom_app;
-- A place, once seen, is kept: nothing updates or deletes one.
REVOKE UPDATE, DELETE ON mail_places FROM fathom_app;

CREATE POLICY mail_people_custody ON mail_people
    USING (current_setting('app.mail_custody', true) = 'yes')
    WITH CHECK (current_setting('app.mail_custody', true) = 'yes');
CREATE POLICY mail_choices_custody ON mail_choices
    USING (current_setting('app.mail_custody', true) = 'yes')
    WITH CHECK (current_setting('app.mail_custody', true) = 'yes');
CREATE POLICY mail_waiting_custody ON mail_waiting
    USING (current_setting('app.mail_custody', true) = 'yes')
    WITH CHECK (current_setting('app.mail_custody', true) = 'yes');
CREATE POLICY mail_places_custody ON mail_places
    USING (current_setting('app.mail_custody', true) = 'yes')
    WITH CHECK (current_setting('app.mail_custody', true) = 'yes');
CREATE POLICY mail_organisations_custody ON mail_organisations
    USING (current_setting('app.mail_custody', true) = 'yes')
    WITH CHECK (current_setting('app.mail_custody', true) = 'yes');
