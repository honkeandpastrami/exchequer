-- Deleting staged rows looks for the rows paired with, or in conflict with,
-- each of them.
CREATE INDEX staged_row_pair ON staged_row (pair_import_id, pair_statement, pair_position)
    WHERE pair_import_id IS NOT NULL;
CREATE INDEX staged_row_conflict
    ON staged_row (conflict_import_id, conflict_statement, conflict_position)
    WHERE conflict_import_id IS NOT NULL;
