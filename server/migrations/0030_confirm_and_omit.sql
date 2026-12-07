-- The words review shows (design §6.6): a row or statement you ticked is
-- confirmed, and a row that isn't added is omitted.
ALTER TABLE staged_row RENAME COLUMN reviewed TO confirmed;
ALTER TABLE staged_statement RENAME COLUMN reviewed TO confirmed;

ALTER TABLE staged_row DROP CONSTRAINT staged_row_decision_check;
UPDATE staged_row SET decision = 'omit' WHERE decision = 'dont_add';
ALTER TABLE staged_row ADD CONSTRAINT staged_row_decision_check
    CHECK (decision IN ('add', 'add_separately', 'omit'));

ALTER TABLE suggestion_outcome DROP CONSTRAINT suggestion_outcome_suggested_decision_check;
ALTER TABLE suggestion_outcome DROP CONSTRAINT suggestion_outcome_committed_decision_check;
UPDATE suggestion_outcome SET suggested_decision = 'omit' WHERE suggested_decision = 'dont_add';
UPDATE suggestion_outcome SET committed_decision = 'omit' WHERE committed_decision = 'dont_add';
ALTER TABLE suggestion_outcome ADD CONSTRAINT suggestion_outcome_suggested_decision_check
    CHECK (suggested_decision IN ('match', 'new', 'skip', 'replace', 'add', 'add_separately', 'omit'));
ALTER TABLE suggestion_outcome ADD CONSTRAINT suggestion_outcome_committed_decision_check
    CHECK (committed_decision IN ('match', 'new', 'skip', 'replace', 'add', 'add_separately', 'omit'));
