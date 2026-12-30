-- What remote AI was asked about a staged row: a hash of the past transactions
-- like it, its potential transfer matches and what recurring it could pay.
-- While they're the same, asking again would get the same answer.
CREATE TABLE staged_asked (
    import_id uuid NOT NULL,
    statement smallint NOT NULL,
    position  integer NOT NULL,
    evidence  text NOT NULL,
    PRIMARY KEY (import_id, statement, position),
    FOREIGN KEY (import_id, statement, position) REFERENCES staged_row ON DELETE CASCADE
);
