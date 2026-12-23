-- What each file in a watched folder became when it was last read, so a folder
-- is only imported once and a later start reads just what is new in it.
CREATE TABLE watched_files (
    path TEXT PRIMARY KEY,
    size_bytes INTEGER NOT NULL,
    modified_ms INTEGER NOT NULL,
    -- NULL when the file held nothing that could be indexed. Deliberately not a
    -- foreign key: a document the user removes from the library must stay on
    -- record here, or the next pass would import its file again.
    document_id TEXT
) WITHOUT ROWID;
