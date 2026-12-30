-- Only evaluations that ended are kept: one that runs is a job.
SELECT migration_changes('ai_evaluation', deletes => true);
DELETE FROM ai_evaluation WHERE state <> 'done';
SELECT migration_drops('ai_evaluation', 'state');
SELECT migration_drops('ai_evaluation', 'months_done');
SELECT migration_drops('ai_evaluation', 'failure');
ALTER TABLE ai_evaluation
    DROP COLUMN state,
    DROP COLUMN months_done,
    DROP COLUMN failure,
    ALTER COLUMN result SET NOT NULL;
