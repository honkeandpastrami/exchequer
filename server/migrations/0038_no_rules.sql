-- The rules script is gone (design §8): suggestions come from AI. What rules
-- suggested in past imports stays, with its suggester.
SELECT migration_drops('rule_script');
DROP TABLE rule_script;
