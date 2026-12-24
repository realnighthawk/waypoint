-- The agent that made the call for the caller, by the id Tower verified (an OAuth client, a workload). Null is the person themselves.
ALTER TABLE tool_calls ADD COLUMN agent TEXT;
