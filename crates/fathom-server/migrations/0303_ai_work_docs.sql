-- 0303 -- a fifth kind of AI work: drafting documents (sign-off ai-drafts, 2026-12-18).
--
-- 0057 stored what an AI may do as four `kind:level` entries (design, plans, issues, doing).
-- A fifth, `docs` (a runbook or an incident write-up an AI drafts for a person to accept),
-- joins them. A row written before this migration keeps its four entries and is read with
-- `docs` at Ideas; a row written after holds five. Nothing is rewritten here: only the check
-- on the column widens, so every sealed row still verifies as it was.

CREATE OR REPLACE FUNCTION fathom_ai_work_ok(work text[]) RETURNS boolean
    LANGUAGE sql IMMUTABLE AS $fn$
    SELECT work IS NOT NULL
       AND coalesce(array_ndims(work), 1) = 1
       AND (cardinality(work) = 0
            OR (cardinality(work) IN (4, 5)
                AND work[1] IN ('design:off', 'design:ideas', 'design:propose')
                AND work[2] IN ('plans:off', 'plans:ideas', 'plans:propose')
                AND work[3] IN ('issues:off', 'issues:ideas', 'issues:propose')
                AND work[4] IN ('doing:off', 'doing:ideas', 'doing:propose')
                AND (cardinality(work) = 4
                     OR work[5] IN ('docs:off', 'docs:ideas', 'docs:propose'))))
$fn$;
