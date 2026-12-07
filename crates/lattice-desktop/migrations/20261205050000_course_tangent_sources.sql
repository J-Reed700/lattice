-- A course tangent's turn grounds its answers in the course's numbered
-- passages. Creating a tangent also linked every document and web source of the
-- course to the tangent's conversation, and made each document a member of the
-- course's space: a second set of sources that every turn read beside its
-- passages. The web sources held every version of every source, deleted ones
-- included, and the memberships took the course's documents out of General.
-- Remove exactly what creating a tangent wrote.
--
-- Creating a tangent wrote every row at the moment it created the conversation,
-- and a copy of the tangent kept those times. A row a turn later added, re-added
-- or opened carries a time of its own or the page's text, and stays. A
-- membership stays while a conversation of the space still links the document,
-- as every linked document is a member of its conversation's space.

CREATE TEMP TABLE course_tangent_documents AS
SELECT program_id, origin AS document_id
FROM learning_source_library
WHERE kind = 'document'
UNION
SELECT program_id, id
FROM learning_sources
WHERE url IS NULL;

CREATE TEMP TABLE course_tangent_creations AS
SELECT tangent.program_id, conversation.created_at
FROM learning_tangents tangent
JOIN conversations conversation ON conversation.id = tangent.conversation_id;

DELETE FROM conversation_web_sources
WHERE content IS NULL
  AND EXISTS (
    SELECT 1
    FROM learning_tangents tangent
    JOIN learning_sources source ON source.program_id = tangent.program_id
    JOIN course_tangent_creations creation ON creation.program_id = tangent.program_id
    WHERE tangent.conversation_id = conversation_web_sources.conversation_id
      AND source.url = conversation_web_sources.url
      AND creation.created_at = conversation_web_sources.added_at
  );

DELETE FROM conversation_documents
WHERE chunk_id IS NULL
  AND EXISTS (
    SELECT 1
    FROM learning_tangents tangent
    JOIN course_tangent_documents document ON document.program_id = tangent.program_id
    JOIN course_tangent_creations creation ON creation.program_id = tangent.program_id
    WHERE tangent.conversation_id = conversation_documents.conversation_id
      AND document.document_id = conversation_documents.document_id
      AND creation.created_at = conversation_documents.added_at
  );

DELETE FROM document_space_memberships
WHERE EXISTS (
    SELECT 1
    FROM course_tangent_documents document
    JOIN course_tangent_creations creation ON creation.program_id = document.program_id
    WHERE document_space_memberships.space_id = 'space_learning_' || document.program_id
      AND document.document_id = document_space_memberships.document_id
      AND creation.created_at = document_space_memberships.created_at
  )
  AND NOT EXISTS (
    SELECT 1
    FROM conversation_documents linked
    JOIN conversations conversation ON conversation.id = linked.conversation_id
    WHERE conversation.space_id = document_space_memberships.space_id
      AND linked.document_id = document_space_memberships.document_id
  );

DROP TABLE temp.course_tangent_documents;
DROP TABLE temp.course_tangent_creations;
