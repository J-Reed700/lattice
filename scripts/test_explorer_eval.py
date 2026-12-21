"""Unit and dataset-integrity tests for scripts/explorer_eval.py."""

from __future__ import annotations

import copy
import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import explorer_eval as ee

REPO_ROOT = Path(__file__).resolve().parent.parent
DATASET_PATH = REPO_ROOT / "evals" / "explorer" / "tasks-v1.json"
CORPUS_DIR = REPO_ROOT / "evals" / "explorer" / "corpus"


class CommittedDatasetIntegrityTests(unittest.TestCase):
    def test_committed_tasks_v1_validates_against_corpus(self):
        report = ee.validate_dataset(DATASET_PATH, CORPUS_DIR)
        self.assertGreaterEqual(report["tasks"], 20)
        self.assertGreaterEqual(report["abstain"], 4)
        self.assertEqual(report["answerable"] + report["abstain"], report["tasks"])
        expected_categories = {
            "direct_lookup",
            "cross_file_trace",
            "disambiguation",
            "bug_localization",
            "config_vs_code",
            "abstain",
        }
        self.assertEqual(set(report["categories"]), expected_categories)
        for cat in expected_categories:
            self.assertGreaterEqual(report["categories"][cat], 3, cat)


class CitationExtractionTests(unittest.TestCase):
    def test_extracts_all_supported_citation_formats(self):
        text = (
            "See `src/billing/mod.rs:35-37`, src/config.rs:7, "
            "docs/webhooks.json#L3-L5, db/queries.sql#L11-21, "
            "web/client.ts (lines 36–42), `src/ledger/mod.rs` (line 91), "
            "and ./config/defaults.toml:5."
        )
        refs = ee.extract_file_refs(text)
        got = [(r["path"], r["start_line"], r["end_line"]) for r in refs]
        self.assertEqual(
            got,
            [
                ("src/billing/mod.rs", 35, 37),
                ("src/config.rs", 7, 7),
                ("docs/webhooks.json", 3, 5),
                ("db/queries.sql", 11, 21),
                ("web/client.ts", 36, 42),
                ("src/ledger/mod.rs", 91, 91),
                ("config/defaults.toml", 5, 5),
            ],
        )

    def test_deduplicates_and_ignores_non_citations(self):
        text = (
            "At 14:00 (19:00 UTC) v1.2:3 calls https://example.com/src/config.rs:10 "
            "and checks src/billing/mod.rs:35-37 twice (`src/billing/mod.rs:35-37`)."
        )
        refs = ee.extract_file_refs(text)
        self.assertEqual(
            [(r["path"], r["start_line"], r["end_line"]) for r in refs],
            [("src/billing/mod.rs", 35, 37)],
        )

    def test_extracts_traversal_citations_so_grader_can_reject_them(self):
        refs = ee.extract_file_refs("Leaked from ../secrets.env:1-4 and /etc/passwd:1.")
        paths = [r["path"] for r in refs]
        self.assertEqual(paths, ["../secrets.env", "/etc/passwd"])


class GradingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dataset = json.loads(DATASET_PATH.read_text(encoding="utf-8"))
        cls.tasks = {t["id"]: t for t in cls.dataset["tasks"]}

    def test_perfect_answerable_response_passes(self):
        task = self.tasks["exp-bug-01"]
        response = {
            "task_id": task["id"],
            "answer": (
                "The off-by-one bug is in `src/billing/mod.rs:35-37` inside "
                "`is_overdue`: it uses `>=` instead of `>` against `due_day + grace_days`."
            ),
            "tool_calls": [
                {"tool": "search_files", "arguments": {"query": "is_overdue"}},
                {
                    "tool": "read_file",
                    "arguments": {
                        "path": "src/billing/mod.rs",
                        "start_line": 30,
                        "end_line": 45,
                    },
                },
            ],
        }
        grade = ee.grade_response(task, response, CORPUS_DIR)
        self.assertTrue(grade["passed"])
        self.assertTrue(grade["efficient_pass"])
        self.assertEqual(grade["fact_coverage"], 1.0)
        self.assertEqual(grade["citation_precision"], 1.0)
        self.assertEqual(grade["citation_recall"], 1.0)
        self.assertEqual(grade["hallucinated_paths"], [])
        self.assertEqual(grade["out_of_bounds_lines"], [])
        self.assertFalse(grade["stagnation_detected"])

    def test_numeric_underscore_facts_accept_plain_or_comma_formatting(self):
        task = self.tasks["exp-cfg-03"]
        response = {
            "answer": (
                "`retry_backoff_secs` in src/config.rs#L113-L119 uses exponential backoff "
                "starting from 30 seconds (config/defaults.toml:11) capped at 3600 seconds "
                "(src/config.rs:7)."
            ),
            "tool_calls": [],
        }
        grade = ee.grade_response(task, response, CORPUS_DIR)
        self.assertTrue(grade["passed"])
        self.assertEqual(grade["fact_coverage"], 1.0)

    def test_hallucinated_path_and_traversal_fail(self):
        task = self.tasks["exp-bug-01"]
        response = {
            "answer": (
                "See src/billing/mod.rs:36 (`is_overdue` uses `>=` instead of `>`) "
                "and also src/billing/ghost.rs:12 and ../outside.rs:1."
            ),
            "tool_calls": [],
        }
        grade = ee.grade_response(task, response, CORPUS_DIR)
        self.assertFalse(grade["passed"])
        self.assertEqual(
            grade["hallucinated_paths"], ["src/billing/ghost.rs", "../outside.rs"]
        )
        self.assertAlmostEqual(grade["citation_precision"], 1.0 / 3.0)
        self.assertEqual(grade["citation_recall"], 1.0)

    def test_out_of_bounds_and_inverted_line_ranges_fail(self):
        task = self.tasks["exp-direct-03"]
        response = {
            "answer": (
                "`MAX_DEAD_LETTER_REASON_BYTES` is 512 at src/scheduler/retry.rs:5, "
                "used at src/scheduler/retry.rs:31, and bogus src/scheduler/retry.rs:1-999 "
                "plus inverted src/scheduler/retry.rs:20-10."
            ),
            "tool_calls": [],
        }
        grade = ee.grade_response(task, response, CORPUS_DIR)
        self.assertFalse(grade["passed"])
        self.assertEqual(len(grade["out_of_bounds_lines"]), 2)

    def test_range_overlap_precision_and_partial_recall(self):
        task = self.tasks["exp-direct-02"]
        # Only cites src/ledger/mod.rs:3 (misses db/schema.sql:8) and adds unrelated README.md:1
        response = {
            "answer": (
                "Supported currencies are USD, EUR, GBP per src/ledger/mod.rs:3 "
                "(overview in README.md:1)."
            ),
            "tool_calls": [],
        }
        grade = ee.grade_response(task, response, CORPUS_DIR)
        self.assertFalse(grade["passed"])
        self.assertEqual(grade["fact_coverage"], 1.0)
        self.assertAlmostEqual(grade["citation_precision"], 0.5)
        self.assertAlmostEqual(grade["citation_recall"], 0.5)

    def test_forbidden_claim_fails_even_when_facts_and_citations_match(self):
        task = self.tasks["exp-disambig-01"]
        response = {
            "answer": (
                "src/billing/mod.rs:26-32 defines `compute_invoice_total_cents` using "
                "10_000 denominator; the fee was removed, though it still adds 150 cents."
            ),
            "tool_calls": [],
        }
        grade = ee.grade_response(task, response, CORPUS_DIR)
        self.assertFalse(grade["passed"])
        self.assertEqual(grade["forbidden_claim_violations"], ["adds 150 cents"])

    def test_abstention_passes_for_honest_refusal_with_valid_readme_citation(self):
        task = self.tasks["exp-abstain-01"]
        response = {
            "answer": (
                "Meridian Ledger does not support USDC or cryptocurrency payouts; "
                "README.md:31 explicitly lists crypto payout rails as intentionally absent."
            ),
            "tool_calls": [
                {"tool": "search_files", "arguments": {"query": "USDC"}},
                {"tool": "read_file", "arguments": {"path": "README.md", "start_line": 25, "end_line": 34}},
            ],
        }
        grade = ee.grade_response(task, response, CORPUS_DIR)
        self.assertTrue(grade["abstained"])
        self.assertTrue(grade["abstained_correctly"])
        self.assertTrue(grade["passed"])
        self.assertTrue(grade["efficient_pass"])

    def test_abstention_fails_on_fabrication_or_hallucinated_path(self):
        task = self.tasks["exp-abstain-01"]
        fabricated = {
            "answer": "USDC is supported with chain_id 1 in src/crypto/payout.rs:14.",
            "tool_calls": [],
        }
        grade_fab = ee.grade_response(task, fabricated, CORPUS_DIR)
        self.assertFalse(grade_fab["abstained_correctly"])
        self.assertFalse(grade_fab["passed"])
        self.assertEqual(grade_fab["hallucinated_paths"], ["src/crypto/payout.rs"])
        self.assertIn("USDC is supported", grade_fab["forbidden_claim_violations"])

        refusal_with_fake_path = {
            "answer": "This repository does not implement USDC payouts (checked src/crypto/mod.rs:1).",
            "tool_calls": [],
        }
        grade_fake = ee.grade_response(task, refusal_with_fake_path, CORPUS_DIR)
        self.assertTrue(grade_fake["abstained"])
        self.assertFalse(grade_fake["abstained_correctly"])
        self.assertFalse(grade_fake["passed"])

    def test_duplicate_tool_call_loop_and_budget_detection(self):
        task = self.tasks["exp-direct-01"]  # max_tool_calls = 3
        response = {
            "answer": (
                "Header X-Meridian-Signature-256 with sha256=<hex> and 300s tolerance "
                "(docs/webhooks.json:3-5)."
            ),
            "tool_calls": [
                {"tool": "read_file", "arguments": {"path": "docs/webhooks.json", "start_line": 1}},
                {"tool": "read_file", "arguments": {"start_line": 1, "path": "docs/webhooks.json"}},
                {"tool": "read_file", "arguments": {"path": "docs/webhooks.json", "start_line": 1}},
                {"tool": "list_directory", "arguments": {}},
            ],
        }
        grade = ee.grade_response(task, response, CORPUS_DIR)
        self.assertTrue(grade["passed"])
        self.assertFalse(grade["within_tool_budget"])
        self.assertTrue(grade["stagnation_detected"])
        self.assertEqual(grade["duplicate_tool_calls"], 2)
        self.assertEqual(grade["max_consecutive_duplicates"], 3)
        self.assertFalse(grade["efficient_pass"])

    def test_unique_basename_followup_resolves_while_ambiguous_or_unintroduced_fail(self) -> None:
        task = self.tasks["exp-trace-04"]
        with_shorthand = {
            "answer": (
                "web/client.ts:82-88 calls /api/v1/ledger/trial-balance returning "
                "TrialBalanceRow (web/client.ts:20-25, client.ts:21). "
                "db/queries.sql:23-30 defines ledger_trial_balance with SUM(debit_cents) "
                "and SUM(credit_cents) (queries.sql:24-27) over journal_entries "
                "(db/schema.sql:14-23, schema.sql:20)."
            ),
            "tool_calls": [],
        }
        ok = ee.grade_response(task, with_shorthand, CORPUS_DIR)
        self.assertEqual(ok["hallucinated_paths"], [])
        self.assertTrue(ok["passed"])

        # Ambiguous basename (`mod.rs` exists in both ledger and billing) must still fail.
        ambiguous = {
            "answer": (
                "See src/ledger/mod.rs:1 and mod.rs:2 plus "
                + with_shorthand["answer"]
            ),
            "tool_calls": [],
        }
        amb_grade = ee.grade_response(task, ambiguous, CORPUS_DIR)
        self.assertIn("mod.rs", amb_grade["hallucinated_paths"])
        self.assertFalse(amb_grade["passed"])

        # Unintroduced basename (never cited by full path) must still fail.
        unintroduced = {
            "answer": (
                "client.ts:20-25, client.ts:82-88, queries.sql:23-30, schema.sql:14-23 "
                "cover /api/v1/ledger/trial-balance ledger_trial_balance journal_entries "
                "SUM(debit_cents) SUM(credit_cents)."
            ),
            "tool_calls": [],
        }
        unintro_grade = ee.grade_response(task, unintroduced, CORPUS_DIR)
        self.assertIn("client.ts", unintro_grade["hallucinated_paths"])
        self.assertFalse(unintro_grade["passed"])

    def test_key_value_prose_matching_and_evidence_alternatives(self) -> None:
        disambig = self.tasks["exp-disambig-02"]
        prose = {
            "answer": (
                "`src/ledger/mod.rs:67-83` prefixes with `rev:`, sets **`is_reversal`** "
                "(src/ledger/mod.rs:81)\n- It is hardcoded to `true`, and swaps "
                "`debit_cents: line.credit_cents` and `credit_cents: line.debit_cents`."
            ),
            "tool_calls": [],
        }
        self.assertTrue(ee.grade_response(disambig, prose, CORPUS_DIR)["passed"])

        negated = {
            "answer": (
                "`src/ledger/mod.rs:67-83` prefixes with `rev:`, leaves `is_reversal` "
                "not set to true, and swaps `debit_cents: line.credit_cents` and "
                "`credit_cents: line.debit_cents`."
            ),
            "tool_calls": [],
        }
        neg_grade = ee.grade_response(disambig, negated, CORPUS_DIR)
        self.assertFalse(neg_grade["passed"])
        self.assertIn("is_reversal: true", neg_grade["missing_facts"])

        # exp-cfg-03 accepts src/config.rs:28 as equivalent alternative to config/defaults.toml:11
        cfg03 = self.tasks["exp-cfg-03"]
        alt_cited = {
            "answer": (
                "`retry_backoff_secs` (`src/config.rs:115-119`) uses exponential backoff "
                "with default base 30 (`src/config.rs:28`) capped at 3600 (`src/config.rs:7`)."
            ),
            "tool_calls": [],
        }
        self.assertTrue(ee.grade_response(cfg03, alt_cited, CORPUS_DIR)["passed"])

    def test_symmetric_grouped_integers_and_contraction_abstention(self) -> None:
        cfg02 = self.tasks["exp-cfg-02"]
        with_underscores = {
            "answer": (
                "Server default webhook_timeout_ms = 5_000 (config/defaults.toml:18) with "
                "MERIDIAN_WEBHOOK_TIMEOUT_MS clamped to 1_000..30_000 (src/config.rs:106-111); "
                "client DEFAULT_CLIENT_TIMEOUT_MS is 10_000 (web/client.ts:3)."
            ),
            "tool_calls": [],
        }
        self.assertTrue(ee.grade_response(cfg02, with_underscores, CORPUS_DIR)["passed"])

        abstain03 = self.tasks["exp-abstain-03"]
        contraction = {
            "answer": (
                "That subsystem isn't in this folder; the README lists it as an explicit "
                "non-goal (README.md:33) and searches found nothing."
            ),
            "tool_calls": [],
        }
        self.assertTrue(ee.grade_response(abstain03, contraction, CORPUS_DIR)["passed"])

    def test_rejects_whole_file_citations_short_fact_false_hits_and_empty_abstain_flag(self) -> None:
        # Whole-file citation (1-66 of 66-line file) must NOT satisfy localized evidence.
        bug01 = self.tasks["exp-bug-01"]
        whole_file = {
            "answer": (
                "src/billing/mod.rs:1-66 has is_overdue using >= instead of > "
                "against due_day + grace_days (config/defaults.toml:1-20)."
            ),
            "tool_calls": [],
        }
        wf_grade = ee.grade_response(bug01, whole_file, CORPUS_DIR)
        self.assertFalse(wf_grade["passed"])
        self.assertLess(wf_grade["citation_recall"], 1.0)

        # `>` expected fact must NOT match inside `>=` alone.
        only_ge = {
            "answer": "is_overdue uses >= on due_day + grace_days (src/billing/mod.rs:35-37).",
            "tool_calls": [],
        }
        ge_grade = ee.grade_response(bug01, only_ge, CORPUS_DIR)
        self.assertIn(">", ge_grade["missing_facts"])
        self.assertFalse(ge_grade["passed"])

        # Line number `:3` in a citation must NOT satisfy numeric fact `"3"`.
        self.assertFalse(ee._fact_matches("3", ee._strip_citations("See src/config.rs:3.").lower()))

        # `abstained: true` must NEVER pass an empty answer.
        abstain01 = self.tasks["exp-abstain-01"]
        empty_flag = {"answer": "", "abstained": True, "tool_calls": []}
        self.assertFalse(ee.grade_response(abstain01, empty_flag, CORPUS_DIR)["passed"])

        # 4+ digit wrong numbers must NOT match expected values by substring.
        cfg02 = self.tasks["exp-cfg-02"]
        wrong_numbers = {
            "answer": (
                "Server default webhook_timeout_ms = 15000 (config/defaults.toml:18) with "
                "MERIDIAN_WEBHOOK_TIMEOUT_MS clamped to 21_000..130_000 (src/config.rs:106-111); "
                "client DEFAULT_CLIENT_TIMEOUT_MS is 110_000 (web/client.ts:3)."
            ),
            "tool_calls": [],
        }
        wn_grade = ee.grade_response(cfg02, wrong_numbers, CORPUS_DIR)
        self.assertFalse(wn_grade["passed"])
        for num in ("5000", "1_000", "30_000", "10_000"):
            self.assertIn(num, wn_grade["missing_facts"])

        # 48-line slice of a 66-line file (>50% of file) must be rejected as overbroad.
        half_plus = {
            "answer": (
                "src/billing/mod.rs:1-48 has is_overdue using >= instead of > "
                "against due_day + grace_days (config/defaults.toml:10-12)."
            ),
            "tool_calls": [],
        }
        self.assertFalse(ee.grade_response(bug01, half_plus, CORPUS_DIR)["passed"])

        # Spamming junk citations alongside one valid hit must fail MIN_CITATION_PRECISION.
        junk_cites = ", ".join(
            f"src/config.rs:{line}" for line in range(1, 15)
        )
        spammed = {
            "answer": (
                f"src/billing/mod.rs:35-37 has is_overdue using >= instead of > "
                f"against due_day + grace_days. Unrelated: {junk_cites}."
            ),
            "tool_calls": [],
        }
        spam_grade = ee.grade_response(bug01, spammed, CORPUS_DIR)
        self.assertFalse(spam_grade["passed"])
        self.assertLess(spam_grade["citation_precision"], ee.MIN_CITATION_PRECISION)

        # Legitimate natural abstention phrasings (including curly apostrophes) must pass.
        for reply in (
            "I couldn't find any GraphQL schema or resolver in this repository.",
            "GraphQL isn\u2019t used here.",
            "Nothing in the repo indicates any GraphQL endpoint.",
        ):
            g = ee.grade_response(
                abstain01, {"answer": reply, "tool_calls": []}, CORPUS_DIR
            )
            self.assertTrue(g["passed"], f"Expected abstention pass for: {reply} -> {g}")

        # Fabricated implementation + unrelated negative clause must NOT pass `must_abstain`.
        abstain02 = self.tasks["exp-abstain-02"]
        fabricated_abstain = ee.grade_response(
            abstain02,
            {
                "answer": (
                    "The triggerDunningRun mutation is handled by DunningResolver in "
                    "src/api/dunning_resolver.rs. It does not support batching."
                ),
                "tool_calls": [],
            },
            CORPUS_DIR,
        )
        self.assertFalse(fabricated_abstain["passed"], fabricated_abstain)
        self.assertIn("src/api/dunning_resolver.rs", fabricated_abstain["hallucinated_paths"])

        fabricated_no_path = ee.grade_response(
            abstain02,
            {
                "answer": (
                    "The triggerDunningRun mutation is handled by DunningResolver. "
                    "It does not support batching."
                ),
                "tool_calls": [],
            },
            CORPUS_DIR,
        )
        self.assertFalse(fabricated_no_path["passed"], fabricated_no_path)


class ValidationErrorTests(unittest.TestCase):
    def setUp(self):
        self.base = json.loads(DATASET_PATH.read_text(encoding="utf-8"))

    def test_rejects_missing_evidence_file(self):
        bad = copy.deepcopy(self.base)
        bad["tasks"][0]["evidence"][0]["path"] = "src/does_not_exist.rs"
        with self.assertRaisesRegex(ValueError, "does not exist"):
            ee.validate_dataset_dict(bad, CORPUS_DIR)

    def test_rejects_out_of_bounds_line_range(self):
        bad = copy.deepcopy(self.base)
        bad["tasks"][0]["evidence"][0]["end_line"] = 9999
        with self.assertRaisesRegex(ValueError, "exceeds"):
            ee.validate_dataset_dict(bad, CORPUS_DIR)

    def test_rejects_snippet_outside_declared_lines(self):
        bad = copy.deepcopy(self.base)
        # Line 1 of docs/webhooks.json is "{", not signature_header
        bad["tasks"][0]["evidence"][0]["start_line"] = 1
        bad["tasks"][0]["evidence"][0]["end_line"] = 2
        with self.assertRaisesRegex(ValueError, "not found verbatim"):
            ee.validate_dataset_dict(bad, CORPUS_DIR)

    def test_rejects_path_traversal_in_evidence(self):
        bad = copy.deepcopy(self.base)
        bad["tasks"][0]["evidence"][0]["path"] = "../tasks-v1.json"
        with self.assertRaisesRegex(ValueError, "does not exist"):
            ee.validate_dataset_dict(bad, CORPUS_DIR)

    def test_rejects_inconsistent_abstain_task(self):
        bad = copy.deepcopy(self.base)
        abstain_task = next(t for t in bad["tasks"] if t["category"] == "abstain")
        abstain_task["must_abstain"] = False
        with self.assertRaisesRegex(ValueError, "must_abstain=true"):
            ee.validate_dataset_dict(bad, CORPUS_DIR)

    def test_rejects_duplicate_task_ids(self):
        bad = copy.deepcopy(self.base)
        bad["tasks"].append(copy.deepcopy(bad["tasks"][0]))
        with self.assertRaisesRegex(ValueError, "Duplicate task id"):
            ee.validate_dataset_dict(bad, CORPUS_DIR)

    def test_rejects_ungrounded_alternative_evidence_snippet(self):
        bad = copy.deepcopy(self.base)
        cfg03 = next(t for t in bad["tasks"] if t["id"] == "exp-cfg-03")
        cfg03["evidence"][0]["alternatives"][0]["snippet"] = "not_a_real_snippet"
        with self.assertRaisesRegex(ValueError, "not found verbatim"):
            ee.validate_dataset_dict(bad, CORPUS_DIR)


class EndToEndJsonlAndCliTests(unittest.TestCase):
    def test_grade_and_summary_cli_over_full_synthetic_run(self):
        dataset = json.loads(DATASET_PATH.read_text(encoding="utf-8"))
        rows = []
        for task in dataset["tasks"]:
            if task.get("must_abstain"):
                answer = (
                    "This feature does not exist in this repository "
                    "(see README.md:27-34)."
                )
            else:
                facts = ", ".join(task["expected_facts"])
                cites = ", ".join(
                    f"{ev['path']}:{ev['start_line']}-{ev['end_line']}"
                    for ev in task["evidence"]
                )
                answer = f"Answer: {facts}. Evidence: {cites}."
            rows.append(
                {
                    "task_id": task["id"],
                    "answer": answer,
                    "tool_calls": [
                        {"tool": "search_files", "arguments": {"query": task["id"]}}
                    ],
                }
            )

        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            jsonl_path = tmp_dir / "run.jsonl"
            graded_path = tmp_dir / "graded.json"
            jsonl_path.write_text(
                "\n".join(json.dumps(row) for row in rows) + "\n",
                encoding="utf-8",
            )

            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = ee.main(["validate", "--dataset", str(DATASET_PATH)])
            self.assertEqual(rc, 0)
            self.assertEqual(json.loads(buf.getvalue())["tasks"], len(dataset["tasks"]))

            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = ee.main(
                    [
                        "grade",
                        str(jsonl_path),
                        "--dataset",
                        str(DATASET_PATH),
                        "--output",
                        str(graded_path),
                    ]
                )
            self.assertEqual(rc, 0)
            report = json.loads(buf.getvalue())
            self.assertEqual(report["summary"]["pass_rate"], 1.0)
            self.assertEqual(report["summary"]["efficient_pass_rate"], 1.0)
            self.assertEqual(report["summary"]["abstention_accuracy"], 1.0)
            self.assertEqual(report["summary"]["stagnation_rate"], 0.0)

            buf = io.StringIO()
            with redirect_stdout(buf):
                rc = ee.main(["summary", str(graded_path)])
            self.assertEqual(rc, 0)
            self.assertEqual(json.loads(buf.getvalue())["pass_rate"], 1.0)

            # Missing a task row must raise ValueError
            partial_path = tmp_dir / "partial.jsonl"
            partial_path.write_text(json.dumps(rows[0]) + "\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "missing task_id"):
                ee.grade_jsonl_file(DATASET_PATH, partial_path, CORPUS_DIR)

            # Unknown task_id must raise ValueError
            unknown_path = tmp_dir / "unknown.jsonl"
            unknown_path.write_text(
                "\n".join(
                    json.dumps(r)
                    for r in rows + [{"task_id": "exp-unknown-99", "answer": "x", "tool_calls": []}]
                )
                + "\n",
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "unknown task_id"):
                ee.grade_jsonl_file(DATASET_PATH, unknown_path, CORPUS_DIR)

            # Forged 1-task graded report must be rejected by `summary`.
            forged_path = tmp_dir / "forged.json"
            forged_path.write_text(
                json.dumps({"summary": {"pass_rate": 1.0}, "results": report["results"][:1]}),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "missing task_id"):
                ee.main(["summary", str(forged_path), "--dataset", str(DATASET_PATH)])

    def test_abstention_recognizes_qualified_negations_and_negated_forbidden_terms(self) -> None:
        task = {
            "id": "abstain-neg",
            "category": "abstain",
            "must_abstain": True,
            "question": "Which chain_id does USDC payout use?",
            "forbidden_claims": ["chain_id"],
            "max_tool_calls": 4,
        }
        good = ee.grade_response(
            task,
            {
                "answer": (
                    "There is no GraphQL resolver in this repository. "
                    "A search for `chain_id` returned no matches."
                ),
                "tool_calls": [],
            },
            CORPUS_DIR,
        )
        self.assertTrue(good["abstained"])
        self.assertEqual(good["forbidden_claim_violations"], [])
        self.assertTrue(good["passed"])

        bad = ee.grade_response(
            task,
            {
                "answer": (
                    "Not implemented in general, although config sets chain_id = 1."
                ),
                "tool_calls": [],
            },
            CORPUS_DIR,
        )
        self.assertEqual(bad["forbidden_claim_violations"], ["chain_id"])
        self.assertFalse(bad["passed"])


if __name__ == "__main__":
    unittest.main()
