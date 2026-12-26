-- AI agents signed in through the browser (design §10). An agent is a token,
-- like any other session, plus its short-lived secrets: OAuth's access and
-- refresh tokens.
ALTER TABLE api_token
    -- What it opens.
    ADD COLUMN access text[] NOT NULL DEFAULT '{api}'
        CHECK (access <@ '{api,mcp}' AND access <> '{}'),
    DROP CONSTRAINT api_token_kind_check,
    ADD CONSTRAINT api_token_kind_check
        CHECK (kind IN ('browser', 'cli', 'script', 'agent'));

CREATE TABLE agent (
    token_id  uuid PRIMARY KEY REFERENCES api_token,
    -- The HTTPS address of its identity document, and the name in it.
    client_id text NOT NULL,
    name      text NOT NULL
);

-- An agent keeps every access token until it expires. A refresh token is
-- used once.
CREATE TABLE agent_secret (
    id          uuid PRIMARY KEY,
    token_id    uuid NOT NULL REFERENCES agent,
    kind        text NOT NULL CHECK (kind IN ('access', 'refresh')),
    secret_hash text NOT NULL,
    expires_at  timestamptz NOT NULL,
    used_at     timestamptz
);
CREATE INDEX agent_secret_token ON agent_secret (token_id);

-- Approved, and not yet collected by the agent.
CREATE TABLE agent_code (
    id           uuid PRIMARY KEY,
    secret_hash  text NOT NULL,
    client_id    text NOT NULL,
    name         text NOT NULL,
    redirect_uri text NOT NULL,
    challenge    text NOT NULL,
    user_id      uuid NOT NULL REFERENCES app_user,
    passkey_id   uuid REFERENCES passkey ON DELETE SET NULL,
    expires_at   timestamptz NOT NULL
);
