-- A course tangent's course turn supplies its instructions and the facts of its
-- course and lesson. Creating a tangent used to store the same facts twice more:
-- as the conversation's own system prompt, and as the prompt of the course's
-- space, which went stale as the course changed. Either would tell the model
-- again what its turn already says. Clear exactly the prompts that creating a
-- tangent generated, and no other: each is matched from its fixed opening to its
-- fixed closing sentence, so a prompt the learner added to is left whole. GLOB,
-- not LIKE: it matches case and treats `_` as itself.
UPDATE conversations
SET system_prompt = NULL
WHERE id IN (SELECT conversation_id FROM learning_tangents)
  AND system_prompt GLOB 'You are an interactive AI study tutor for the course "*Help the learner explore their questions deeply while connecting insights back to the course concepts.';

UPDATE conversation_spaces
SET space_prompt = NULL
WHERE id GLOB 'space_learning_*'
  AND space_prompt GLOB 'You are a study guide tutor for the course "*). Help the learner explore side-questions and tangents deeply while connecting insights back to the course curriculum.';
