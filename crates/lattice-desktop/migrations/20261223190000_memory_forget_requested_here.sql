-- Records that this device asked the Hub to forget a memory it had pulled.
--
-- When the Hub agrees, the memory comes back in the next sync as forgotten, just
-- as it does when somebody else removes it there. Only the second is a withdrawal:
-- after the first, the user can still restore the copy they forgot themselves.
ALTER TABLE hub_pulled_memories
    ADD COLUMN forget_requested_here INTEGER NOT NULL DEFAULT 0
    CHECK (forget_requested_here IN (0, 1));
