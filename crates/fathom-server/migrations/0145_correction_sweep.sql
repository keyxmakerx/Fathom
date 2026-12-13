-- 0145 -- decided cable corrections are cleared a year after their decision (#126).
--
-- An open correction never is. The app role gains DELETE for this alone: the policies hold the
-- age and the state, and only a transaction that set `app.correction_sweep`
-- (`corrections::sweep`, daily) may use them, so no request path deletes a correction. The
-- send and the dismissal stay on the organisation's chain (0302), an accept in the design's
-- history. `corrections::KEEP_DECIDED_DAYS` holds the same year.
--
-- Nothing here reads a table, so invariant 11 does not arise.

GRANT DELETE ON cable_corrections TO fathom_app;

CREATE POLICY cable_corrections_swept ON cable_corrections
    FOR DELETE USING (current_setting('app.correction_sweep', true) = 'yes'
                      AND state <> 'open'
                      AND decided_at < now() - interval '365 days');
-- A DELETE with a WHERE clause also needs the rows visible to SELECT; the sweep sees only the
-- rows it may delete.
CREATE POLICY cable_corrections_sweep_sees ON cable_corrections
    FOR SELECT USING (current_setting('app.correction_sweep', true) = 'yes'
                      AND state <> 'open'
                      AND decided_at < now() - interval '365 days');
