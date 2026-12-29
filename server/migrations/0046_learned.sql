-- What a local AI method learned from the ledger and takes long to learn: kept
-- so a restart doesn't learn it again. It can always be learned again.
CREATE TABLE learned (
    method     text PRIMARY KEY,
    -- The history it's from.
    snapshot   text NOT NULL,
    model      jsonb NOT NULL,
    learned_at timestamptz NOT NULL DEFAULT now()
);
