# Flashcard Generation & Study Recall Evals

Offline source dataset and deterministic grader for evaluating generated Q&A, Cloze, and Quiz flashcards against Lattice's study deck and recall card contracts (`crates/lattice-learning/src/recall/study_dto.rs`, `recall_content.rs`, and `study_generation.rs`).

## Files

| File | Purpose |
|---|---|
| `flashcard-sources-v1.json` | 13 technical and prose source passages across 6 domains (systems programming, networking, biology, law, history, math/algorithms) with verbatim `key_concepts` anchors and `ungrounded_distractor_traps`. |
| `../../scripts/flashcard_eval.py` | Standard-library dataset validator, deterministic deck grader, and CLI (`validate`, `grade`, `summary`). |
| `../../scripts/test_flashcard_eval.py` | Unit tests covering dataset validation, Q&A/Cloze/Quiz schema checks, grounding, standalone prompts, duplicate detection, distractor quality, and CLI workflows. |

## Card Format Contracts

The grader accepts both short eval format names (`qa`, `cloze`, `quiz`) and Lattice's recall wire names (`question_answer`, `cloze`, `multiple_choice`):

- **`qa` / `question_answer`**: Non-empty `question` (or `prompt`) and `answer` that do not trivially echo each other.
- **`cloze`**: Non-empty `text` containing one or more well-formed `{{cN::answer}}` (or `{{cN::answer::hint}}`, `N >= 1`) deletions with non-empty deletion text, no unclosed/malformed `{{...}}` tags, and at least two surrounding context words outside deletions.
- **`quiz` / `multiple_choice`**: Non-empty `question`, at least 3 case-insensitively unique non-empty `options` (or `choices`), an integer (non-boolean) `correct_index` in range, consistency with `answer` when supplied, and non-trivial distractors (rejects lazy meta-choices like `"All of the above"`, `"None of the above"`, `"Both A and B"`, placeholders, and near-duplicate distractors with token Jaccard `>= 0.85`).

## Validation Guarantees

`scripts/flashcard_eval.py validate` checks:

- Valid JSON schema (`schema_version == 1`), unique source IDs, valid formats, positive integer `target_count`, and non-empty passages.
- Every `key_concepts[*].anchor` appears verbatim in its source `passage`.
- No `ungrounded_distractor_traps` entry appears in its source `passage`.

## Grading Dimensions

`grade_deck(source_case, generated_cards)` scores five deterministic dimensions:

1. **Schema & format validity** (`schema_valid_rate`): Structural validity for `qa`, `cloze`, and `quiz`, including distractor quality on quizzes.
2. **Source grounding** (`grounding_rate`): Checks the card's answer (and full cloze statement / optional explanation) against ungrounded distractor traps, passage numeric fidelity, and passage content-token support. Distractors on quiz cards are intentionally excluded from grounding so plausible false choices are not penalized.
3. **Standalone answerability** (`standalone_rate`): Flags context-dependent prompt leaks (e.g., `"According to the text above"`, `"In this passage"`, `"mentioned earlier"`).
4. **Non-duplication** (`non_duplication_rate`, `duplicate_pairs`): Flags near-duplicate card pairs within a deck when combined token Jaccard `>= 0.65` or prompt token Jaccard `>= 0.70`.
5. **Concept coverage** (`concept_coverage`): Share of `key_concepts` covered by format-valid, grounded cards in the deck.

## Usage

```bash
python3 scripts/flashcard_eval.py validate
python3 scripts/flashcard_eval.py grade path/to/decks.jsonl --out graded.json
python3 scripts/flashcard_eval.py summary path/to/decks.jsonl
python3 -m unittest discover -s scripts -p 'test_flashcard_eval.py'
```

Each line of `decks.jsonl` should be a JSON object with `source_id` and `cards`:

```json
{"source_id": "sys-epoll-modes", "cards": [{"format": "qa", "question": "...", "answer": "..."}]}
```
