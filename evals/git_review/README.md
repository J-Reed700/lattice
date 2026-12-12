# Review with AI evals

What `docs/design/2026-12-11-review.md` §15 asks to be measured for the background pass of "Review with AI"
(`git_review.pass`, §10.9): change sets with seeded defects, scored on the recall and precision of the drafts the pass
writes against the defects' known `(path, lines, kind)`. Run it when the pass's prompts, its checks or its grouping
change, not on a schedule.

| File | What it is |
|---|---|
| `sets/NN-name.json` | One change set: the files before and after, and the defects the change plants. |
| `results/<model>/` | Saved runs, when there are any. A report names the model that served it. |

## A change set

```json
{
  "name": "python-inventory-feature",
  "language": "python",
  "about": "a feature that adds two queries",
  "title": "Search and restock history",
  "base": [{ "path": "inventory.py", "text": "…" }],
  "head": [{ "path": "inventory.py", "text": "…" }],
  "defects": [
    { "id": "inventory-sql-injection", "pattern": "security.sql_injection",
      "path": "inventory.py", "start": 20, "end": 20, "kind": "must_fix" }
  ]
}
```

- `base` and `head` are every file of the repository before and after, so a file in one and not the other is added or
  deleted. The runner commits both and reviews `head` against `base` as a branch review would.
- A defect names the lines of the **new** version it is on (both included), the kind of comment it deserves
  (`must_fix`, `question`, `comment`, `nit`, `praise`) and the pattern of the code-review drills' catalogue it is an
  instance of (`crates/lattice-core/src/domain/learning/drills/catalogue/patterns.rs`, from the 2026-11-04 design),
  which is where the seeds come from: a drill's key already holds an exact span, a pattern and a severity (critical and
  major are `must_fix`, minor is `comment`, nit is `nit`).
- A set with no defects plants nothing. It is how precision is measured: every draft on it is a false alarm.

The sets mix languages (Python, TypeScript, Go, Rust, shell, SQL, Java) and kinds of change (a feature that adds code, a
change of three files with one secret among harmless edits, a refactor and a rename that plant nothing). No prompt or check
of the pass names a language or a project, and the sets are not to be used to tune one to them: add a set, in a language
the pass has not seen, before adding a rule.

The data is checked by `the_sets_plant_defects_in_the_change_and_mix_languages_and_kinds_of_change` (every span is inside
its file and on a line the change touched, every pattern is in the catalogue, at least six languages and two clean sets).

## What is scored

For each set, and over all of them and each language:

- **Recall**: defects found over defects. A defect is found when some draft on the new version of its file overlaps its
  lines. "Found near" counts a draft within two lines too, which is the same find with the lines a little off; it is
  reported beside the exact count, never instead of it.
- **Precision**: drafts that overlap a defect over drafts written.
- **Kind agreement**: of the defects found, those some overlapping draft has the defect's kind for.
- **Clean sets with drafts**: how many sets that plant nothing got a draft anyway.

A score cannot tell a false alarm from a real problem the set did not plant. Every draft is in the report with its lines,
kind and text: read the ones no defect claims before quoting a precision.

## Run it

The same runner is tested without a model (a script answers with the planted defects, and with a wrong comment for each
right one), so the scoring and the plumbing are checked on every test run. Over a real model it is an ignored test that
makes real requests:

```sh
LATTICE_LLAMACPP_SETTINGS=settings.json LATTICE_REVIEW_EVAL_OUT=run-1.json \
  cargo test -p lattice-desktop --lib live_pass_eval -- --ignored --nocapture --test-threads=1
```

`LATTICE_LLAMACPP_SETTINGS` names the settings file the live tests read, as for the drill and coding evals, and
`LATTICE_LLAMACPP_AUTH_HEADER_VALUE` carries the value of the header it names, if it names one. Set
`LATTICE_REVIEW_EVAL_VERIFY=0` to run without the second look (the check of each draft against its lines) and see what it
buys: run both, and compare recall and precision. The report is written to `LATTICE_REVIEW_EVAL_OUT` as JSON.

Each set runs through the shipped code: a review of the change in an in-memory repository, a chat bound to it, and the
pass's `PassRun` over the files the filter shows, so the grouping, the prompts, the checks of `propose_comment` and the
second look are the app's.

## Reading a run

A model's answers vary, so one or two defects' difference between runs is noise. Keep the run and the model's name
together; a saved report names the model it used. Compare a change to the pass with a run of the same model made before it,
and say what moved: recall for a change meant to find more, precision for one meant to say less.
