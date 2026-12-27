-- An AI agent that sends a file may say which account it's for (design §20):
-- a suggestion, made by the agent.
ALTER TABLE suggester DROP CONSTRAINT suggester_kind_check;
ALTER TABLE suggester ADD CONSTRAINT suggester_kind_check
    CHECK (kind IN ('rule', 'local', 'remote', 'match', 'agent'));

-- It may also change a staged row (design §20): what it set, and hasn't been
-- set by a person since, waits for one to confirm. `agent_id` is the last
-- agent that did.
ALTER TABLE staged_row
    ADD COLUMN agent_id uuid REFERENCES suggester,
    ADD COLUMN agent_fields text[] NOT NULL DEFAULT '{}'
        CHECK (agent_fields <@ '{decision,description,tags,counterparty,category,purpose,splits}'),
    ADD CHECK (agent_fields = '{}' OR agent_id IS NOT NULL);
