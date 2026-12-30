-- What a local AI method learned from the ledger and takes long to learn: kept
-- so a restart doesn't learn it again. It can always be learned again.
CREATE TABLE learned (
    method     text PRIMARY KEY,
    -- The history it's from.
    snapshot   text NOT NULL,
    model      jsonb NOT NULL,
    learned_at timestamptz NOT NULL DEFAULT now()
);

-- A comparison of versions of AI on the ledger's own past: counts only.
CREATE TABLE ai_evaluation (
    id          uuid PRIMARY KEY,
    created_at  timestamptz NOT NULL DEFAULT now(),
    -- The period: whole months.
    first_month date NOT NULL,
    months      smallint NOT NULL CHECK (months > 0),
    -- Whether remote AI was asked.
    remote      boolean NOT NULL,
    state       text NOT NULL DEFAULT 'running' CHECK (state IN ('running', 'done', 'failed')),
    months_done smallint NOT NULL DEFAULT 0,
    -- Why it failed.
    failure     text CHECK ((state = 'failed') = (failure IS NOT NULL)),
    result      jsonb CHECK ((state = 'done') = (result IS NOT NULL))
);
-- One at a time.
CREATE UNIQUE INDEX ON ai_evaluation (state) WHERE state = 'running';
