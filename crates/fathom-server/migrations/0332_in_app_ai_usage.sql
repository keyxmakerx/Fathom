-- 0332 -- how much of Fathom's own AI has been used today (ADR-0109 decision 6, the caps).
--
-- One row a day, for the whole server: the calls made and the tokens the provider said it counted.
-- Nothing else: no text, no design, no person. The server refuses a call once the day's calls reach
-- FATHOM_AI_DAILY_CALLS (default 100). It is the operator's tool and is read and written only inside
-- operator custody, like the site settings.
CREATE TABLE IF NOT EXISTS in_app_ai_usage (
    day            date    PRIMARY KEY,
    calls          integer NOT NULL DEFAULT 0 CHECK (calls >= 0),
    input_tokens   bigint  NOT NULL DEFAULT 0 CHECK (input_tokens >= 0),
    output_tokens  bigint  NOT NULL DEFAULT 0 CHECK (output_tokens >= 0)
);

ALTER TABLE in_app_ai_usage ENABLE ROW LEVEL SECURITY;
ALTER TABLE in_app_ai_usage FORCE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS in_app_ai_usage_readable ON in_app_ai_usage;
CREATE POLICY in_app_ai_usage_readable ON in_app_ai_usage
    FOR SELECT USING (current_setting('app.operator_custody', true) = 'yes');
DROP POLICY IF EXISTS in_app_ai_usage_insertable ON in_app_ai_usage;
CREATE POLICY in_app_ai_usage_insertable ON in_app_ai_usage
    FOR INSERT WITH CHECK (current_setting('app.operator_custody', true) = 'yes');
DROP POLICY IF EXISTS in_app_ai_usage_updatable ON in_app_ai_usage;
CREATE POLICY in_app_ai_usage_updatable ON in_app_ai_usage
    FOR UPDATE USING (current_setting('app.operator_custody', true) = 'yes')
            WITH CHECK (current_setting('app.operator_custody', true) = 'yes');

REVOKE DELETE ON in_app_ai_usage FROM fathom_app;
