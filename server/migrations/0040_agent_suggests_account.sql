-- An AI agent that sends a file may say which account it's for (design §20):
-- a suggestion, made by the agent.
ALTER TABLE suggester DROP CONSTRAINT suggester_kind_check;
ALTER TABLE suggester ADD CONSTRAINT suggester_kind_check
    CHECK (kind IN ('rule', 'local', 'remote', 'match', 'agent'));
