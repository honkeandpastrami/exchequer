-- An operation that can take a while: how far it got and, once it ended, its
-- answer. Kept for a day.
CREATE TABLE job (
    id          uuid PRIMARY KEY,
    -- What was asked, as a hash.
    request     text NOT NULL,
    kind        text NOT NULL CHECK (kind IN ('commit', 'commit_ready', 'undo', 'upload',
                                              'refresh', 'account', 'evaluation', 'prices')),
    -- The set or the operation it's about, and the version of it (its
    -- If-Match).
    subject     text,
    version     bigint,
    -- An upload's file.
    file_name   text,
    created_at  timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    -- What it's doing, and how much of that is done. No total: not known.
    phase       text,
    done        integer NOT NULL DEFAULT 0,
    total       integer NOT NULL DEFAULT 0,
    -- Which of the sets being committed.
    part        integer,
    parts       integer,
    -- The answer.
    status      smallint,
    etag        text,
    body        jsonb,
    CHECK ((finished_at IS NULL) = (status IS NULL))
);
-- Asked twice, it runs once.
CREATE UNIQUE INDEX ON job (request) WHERE finished_at IS NULL;
CREATE INDEX ON job (subject);
