-- The Household funds every business: nothing to choose per month.
SELECT migration_drops('settlement_funder');
DROP TABLE settlement_funder;

-- What's staged for a month no longer sets funders. A change to nothing else
-- goes, as when it's edited back to what's in the books.
SELECT migration_changes('staged_change', '{body,before,after}', deletes => true);
UPDATE staged_change
SET body = body - 'funders', before = before - 'funders', after = after - 'funders'
WHERE entity = 'settlement';
DELETE FROM staged_change
WHERE entity = 'settlement' AND problem IS NULL AND before = after;
