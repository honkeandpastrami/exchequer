-- What AI suggests is recorded on commit with what was committed. Now so is
-- what no one was shown, who chose instead, and rows added in parts.

-- For a staged row's label, an answer that isn't its suggestion: another
-- level's was surer, or it's that nothing recurring is paid. Its value has no
-- foreign key: it's a log.
CREATE TABLE staged_unshown (
    import_id    uuid NOT NULL,
    statement    smallint NOT NULL,
    position     integer NOT NULL,
    label        text NOT NULL
                 CHECK (label IN ('counterparty', 'category', 'purpose', 'recurring')),
    suggester_id uuid NOT NULL REFERENCES suggester,
    value        uuid,
    -- Per mille.
    confidence   smallint NOT NULL CHECK (confidence BETWEEN 0 AND 1000),
    PRIMARY KEY (import_id, statement, position, label, suggester_id),
    FOREIGN KEY (import_id, statement, position) REFERENCES staged_row ON DELETE CASCADE
);

ALTER TABLE suggestion_outcome
    -- Whether it was the row's suggestion.
    ADD COLUMN shown     boolean NOT NULL DEFAULT true,
    -- Who set what was committed; null if the suggestion was taken, and for
    -- what was committed before this was recorded.
    ADD COLUMN chosen_by text CHECK (chosen_by IN ('person', 'agent')),
    -- For a row added in parts: what each was given. `committed` is null.
    ADD COLUMN parts     uuid[] CHECK (parts IS NULL OR committed IS NULL);
CREATE INDEX ON suggestion_outcome (transaction_id);
