-- Records how sensitive a memory's space was when the memory was forgotten.
--
-- Lowering a space's level asks about the memories in use there, not the forgotten
-- ones. Restored afterwards, one of those would reach clients nobody was asked about,
-- so a restore compares the level now with this one. NULL means unknown, and such an
-- item is restored as private.
ALTER TABLE conversation_memory_attributes
    ADD COLUMN forgotten_space_level TEXT;
