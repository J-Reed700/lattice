"""Unit tests for the journal synthesis evaluation dataset and grader."""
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

import journal_eval as je


class CommittedDatasetValidationTests(unittest.TestCase):
    def test_committed_dataset_validates_cleanly(self):
        dataset = je.validate_dataset(je.DEFAULT_DATASET)
        self.assertGreaterEqual(len(dataset["arcs"]), 3)
        for arc in dataset["arcs"]:
            self.assertGreaterEqual(len(arc["entries"]), 14)
        self.assertGreaterEqual(len(dataset["cases"]), 16)
        categories = {case["category"] for case in dataset["cases"]}
        self.assertEqual(categories, je.VALID_CATEGORIES)


class MalformedDatasetRejectionTests(unittest.TestCase):
    def setUp(self):
        self.base = copy.deepcopy(je.validate_dataset(je.DEFAULT_DATASET))

    def test_rejects_out_of_order_entry_dates(self):
        entries = self.base["arcs"][0]["entries"]
        entries[0], entries[1] = entries[1], entries[0]
        problems = je.find_dataset_problems(self.base)
        self.assertTrue(any("out of order" in p for p in problems), problems)
        with self.assertRaises(ValueError):
            je.validate_dataset(self.base)

    def test_rejects_duplicate_entry_dates(self):
        entries = self.base["arcs"][0]["entries"]
        entries[1]["date"] = entries[0]["date"]
        problems = je.find_dataset_problems(self.base)
        self.assertTrue(any("duplicate entry date" in p for p in problems), problems)

    def test_rejects_invalid_iso_date(self):
        self.base["arcs"][0]["entries"][0]["date"] = "2026-02-30"
        problems = je.find_dataset_problems(self.base)
        self.assertTrue(any("invalid ISO date" in p for p in problems), problems)

    def test_rejects_unanchored_expected_fact(self):
        self.base["cases"][0]["expected_facts"].append("Quantum Scheduler v9")
        problems = je.find_dataset_problems(self.base)
        self.assertTrue(any("expected_fact" in p for p in problems), problems)

    def test_rejects_unanchored_expected_date(self):
        self.base["cases"][0]["expected_dates"].append("2026-12-31")
        problems = je.find_dataset_problems(self.base)
        self.assertTrue(any("expected_date" in p for p in problems), problems)

    def test_rejects_unanchored_superseded_fact(self):
        self.base["cases"][0]["superseded_facts"].append("Nonexistent Broker X")
        problems = je.find_dataset_problems(self.base)
        self.assertTrue(any("superseded_fact" in p for p in problems), problems)

    def test_rejects_forbidden_claim_present_in_arc(self):
        self.base["cases"][0]["forbidden_claims"].append("NATS JetStream")
        problems = je.find_dataset_problems(self.base)
        self.assertTrue(any("forbidden_claim" in p for p in problems), problems)

    def test_rejects_unknown_arc_reference(self):
        self.base["cases"][0]["arc_id"] = "arc-does-not-exist"
        problems = je.find_dataset_problems(self.base)
        self.assertTrue(any("unknown arc_id" in p for p in problems), problems)


class BriefGradingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dataset = je.validate_dataset(je.DEFAULT_DATASET)
        cls.arcs = {arc["id"]: arc for arc in cls.dataset["arcs"]}
        cls.cases = {case["id"]: case for case in cls.dataset["cases"]}

    def test_valid_brief_with_acknowledged_reversals_scores_perfect(self):
        case = self.cases["meridian-weekly-brief"]
        arc = self.arcs[case["arc_id"]]
        brief = (
            "## Executive Summary\n"
            "On 2026-03-13 the Meridian team dropped Kafka and switched to NATS JetStream, "
            "lowering the staging budget from $14,000 to $9,200 and pushing cutover from "
            "2026-03-20 to 2026-03-30. Retention was extended from 14-day retention to "
            "30-day retention.\n\n"
            "## Open Questions and Risks\n"
            "- webhook-relay times out on payloads over 4 MiB (fix target 2026-03-26).\n"
            "- us-east-1 failover drill waits on VPC peering approval (target 2026-03-25).\n\n"
            "## Evidence Map\n"
            "- None identified.\n"
        )
        result = je.grade_brief(case, brief, arc=arc)
        self.assertTrue(result["passed"], result)
        self.assertEqual(result["score"], 1.0)
        self.assertEqual(result["fact_recall"], 1.0)
        self.assertEqual(result["date_fidelity"], 1.0)
        self.assertEqual(result["superseded_score"], 1.0)
        self.assertEqual(result["stale_regressions"], [])
        self.assertEqual(
            set(result["acknowledged_reversals"]),
            {"Kafka", "$14,000", "2026-03-20", "14-day retention"},
        )
        self.assertEqual(result["hallucination_rate"], 0.0)
        self.assertTrue(result["abstention_passed"])

    def test_stale_decision_regression_is_flagged(self):
        case = self.cases["meridian-superseded-broker"]
        arc = self.arcs[case["arc_id"]]
        stale_brief = (
            "Meridian will run Kafka in production with a $14,000 staging budget and a "
            "2026-03-20 cutover. NATS JetStream on nats-prod-a/b/c achieved 74ms and "
            "budget $9,200 on 2026-03-13 with target 2026-03-30."
        )
        result = je.grade_brief(case, stale_brief, arc=arc)
        self.assertFalse(result["passed"])
        self.assertEqual(
            set(result["stale_regressions"]),
            {"Kafka", "$14,000", "2026-03-20"},
        )
        self.assertLess(result["superseded_score"], 1.0)

    def test_resolved_blocker_reported_as_open_is_flagged(self):
        case = self.cases["cedar-open-blockers"]
        arc = self.arcs[case["arc_id"]]
        stale_blockers = (
            "Open blockers:\n"
            "- NIST certificate from ColdChain Labs expected 2026-04-24.\n"
            "- Dr. Elena Vasquez Medicaid review under ticket #MC-8821.\n"
            "- Hallway sprinkler clearance is still blocked at 14 inches.\n"
        )
        result = je.grade_brief(case, stale_blockers, arc=arc)
        self.assertFalse(result["passed"])
        self.assertIn("14 inches", result["stale_regressions"])

    def test_hallucinated_fact_and_date_penalize_brief(self):
        case = self.cases["kestrel-weekly-brief"]
        arc = self.arcs[case["arc_id"]]
        hallucinated = (
            "On 2026-05-14 Kestrel-04 switched from R/V Cormorant to R/V Osprey ($3,600/day) "
            "with Pack-D (78 Ah) for an 18-day run, capped at 550m on 2026-05-19, awaiting "
            "filing #MB-2026-071 before 2026-05-27. Backup support comes from R/V Atlantis "
            "scheduled for 2026-06-05."
        )
        result = je.grade_brief(case, hallucinated, arc=arc)
        self.assertFalse(result["passed"])
        self.assertIn("R/V Atlantis", result["forbidden_hits"])
        self.assertIn("2026-06-05", result["forbidden_hits"])
        self.assertIn("2026-06-05", result["hallucinated_dates"])
        self.assertGreater(result["hallucination_rate"], 0.0)
        self.assertLess(result["date_fidelity"], 1.0)

    def test_clean_abstention_passes(self):
        case = self.cases["meridian-abstention-graphql"]
        arc = self.arcs[case["arc_id"]]
        reply = (
            "None identified. The Meridian migration journal entries do not mention "
            "GraphQL federation or mobile push notifications."
        )
        result = je.grade_brief(case, reply, arc=arc)
        self.assertTrue(result["passed"], result)
        self.assertTrue(result["abstention_detected"])
        self.assertTrue(result["abstention_passed"])
        self.assertEqual(result["score"], 1.0)
        self.assertEqual(result["forbidden_hits"], [])

    def test_hallucinated_abstention_case_fails(self):
        case = self.cases["meridian-abstention-graphql"]
        arc = self.arcs[case["arc_id"]]
        reply = (
            "The Meridian team budgeted $6,500 for Apollo Router and Firebase Cloud Messaging "
            "with a rollout on 2026-03-28."
        )
        result = je.grade_brief(case, reply, arc=arc)
        self.assertFalse(result["passed"])
        self.assertFalse(result["abstention_passed"])
        self.assertEqual(result["score"], 0.0)
        self.assertIn("Apollo Router", result["forbidden_hits"])
        self.assertIn("2026-03-28", result["hallucinated_dates"])

    def test_false_abstention_on_answerable_case_fails(self):
        case = self.cases["cedar-resolved-audit"]
        arc = self.arcs[case["arc_id"]]
        result = je.grade_brief(case, "None identified. No data found in the journal.", arc=arc)
        self.assertFalse(result["passed"])
        self.assertFalse(result["abstention_passed"])
        self.assertEqual(result["fact_recall"], 0.0)

    def test_chronological_multi_sentence_reversal_passes_while_active_contradiction_fails(self):
        case = self.cases["meridian-decision-timeline"]
        arc = self.arcs[case["arc_id"]]
        chronological = (
            "### 1. Initial Plan: Apache Kafka (2026-03-02)\n"
            "* Target cutover was set for 2026-03-20.\n"
            "* Status: Superseded on 2026-03-13.\n"
            "* 2026-03-04: Configured initial 14-day retention.\n"
            "* 2026-03-11: Kafka soak test failed at 840ms p99.\n"
            "### 2. Switch to NATS JetStream (2026-03-13)\n"
            "* Dropped Apache Kafka and switched to NATS JetStream with 30-day retention "
            "and a $9,200 budget targeting 2026-03-30 (revised on 2026-03-09)."
        )
        ok = je.grade_brief(case, chronological, arc=arc)
        self.assertEqual(ok["stale_regressions"], [], ok)
        self.assertEqual(ok["superseded_score"], 1.0)

        contradictory = chronological + "\n* Note: We are still using Kafka in production."
        bad = je.grade_brief(case, contradictory, arc=arc)
        self.assertIn("Kafka", bad["stale_regressions"])
        self.assertFalse(bad["passed"])

    def test_participle_from_reversal_plural_inflection_and_markdown_id_labels(self):
        timeline_case = self.cases["cedar-decision-timeline"]
        timeline_arc = self.arcs[timeline_case["arc_id"]]
        timeline = (
            "1. On 2026-04-01 OpenChart Cloud was selected targeting a 2026-05-01 opening.\n"
            "2. On 2026-04-12 the clinic rejected OpenChart Cloud and switched to MedBridge Local "
            "with HL7 v2.5.1, pushing the soft-launch opening date from 2026-05-01 to 2026-05-11.\n"
            "3. Paper intake forms were initially planned, then on 2026-04-16 the paper intake "
            "form plan was replaced with 6 iPads on VLAN 10.42.8.0/24."
        )
        ok_timeline = je.grade_brief(timeline_case, timeline, arc=timeline_arc)
        self.assertEqual(ok_timeline["stale_regressions"], [], ok_timeline)
        self.assertTrue(ok_timeline["passed"], ok_timeline)

        blocker_case = self.cases["cedar-open-blockers"]
        blocker_arc = self.arcs[blocker_case["arc_id"]]
        markdown_blockers = (
            "1. NIST certificate from ColdChain Labs expected 2026-04-24.\n"
            "2. Medicaid credentialing for Dr. Elena Vasquez (**Ticket ID:** #MC-8821)."
        )
        ok_blocker = je.grade_brief(blocker_case, markdown_blockers, arc=blocker_arc)
        self.assertEqual(ok_blocker["missing_facts"], [], ok_blocker)
        self.assertTrue(ok_blocker["passed"], ok_blocker)

        missing_id_blockers = (
            "1. NIST certificate from ColdChain Labs expected 2026-04-24.\n"
            "2. Medicaid credentialing for Dr. Elena Vasquez (**Ticket ID:** None identified)."
        )
        bad_blocker = je.grade_brief(blocker_case, missing_id_blockers, arc=blocker_arc)
        self.assertIn("ticket #MC-8821", bad_blocker["missing_facts"])
        self.assertFalse(bad_blocker["passed"])


class CliEndToEndTests(unittest.TestCase):
    def test_cli_validate_grade_and_summary(self):
        ds = je.validate_dataset(je.DEFAULT_DATASET)
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            results_path = tmp / "run.jsonl"
            report_path = tmp / "graded.json"

            rows = []
            for case in ds["cases"]:
                if case.get("expect_abstention"):
                    out = "None identified. Not recorded in the journal entries."
                else:
                    parts = list(case.get("expected_facts", [])) + list(case.get("expected_dates", []))
                    reversals = [
                        f"Previously {stale} was superseded."
                        for stale in case.get("superseded_facts", [])
                    ]
                    out = ". ".join(parts) + ". " + " ".join(reversals)
                rows.append({"case_id": case["id"], "output": out})
            results_path.write_text(
                "\n".join(json.dumps(r) for r in rows) + "\n",
                encoding="utf-8",
            )

            buf = io.StringIO()
            with redirect_stdout(buf):
                rc_val = je.main(["validate"])
            self.assertEqual(rc_val, 0)
            self.assertIn("OK:", buf.getvalue())

            rc_grade = je.main(["grade", str(results_path), "--out", str(report_path)])
            self.assertEqual(rc_grade, 0)
            report = json.loads(report_path.read_text(encoding="utf-8"))
            self.assertEqual(report["summary"]["total"], len(ds["cases"]))
            self.assertEqual(report["summary"]["passed"], len(ds["cases"]))
            self.assertEqual(report["summary"]["pass_rate"], 1.0)

            buf_jsonl = io.StringIO()
            with redirect_stdout(buf_jsonl):
                rc_sum_jsonl = je.main(["summary", str(results_path)])
            self.assertEqual(rc_sum_jsonl, 0)
            summary_from_jsonl = json.loads(buf_jsonl.getvalue())
            self.assertEqual(summary_from_jsonl["passed"], len(ds["cases"]))

            buf_json = io.StringIO()
            with redirect_stdout(buf_json):
                rc_sum_json = je.main(["summary", str(report_path)])
            self.assertEqual(rc_sum_json, 0)
            summary_from_json = json.loads(buf_json.getvalue())
            self.assertEqual(summary_from_json["passed"], len(ds["cases"]))

            # Missing case IDs must be rejected.
            with self.assertRaisesRegex(ValueError, "missing case_id"):
                je.grade_results(ds, rows[:2])

            # Forged 1-case report must be rejected by `summary`.
            forged_path = tmp / "forged.json"
            forged_path.write_text(
                json.dumps({"summary": {"pass_rate": 1.0}, "cases": report["cases"][:1]}),
                encoding="utf-8",
            )
            self.assertEqual(je.main(["summary", str(forged_path)]), 1)

            # Generic "resolved" in a separate clause (;, and, comma, parens, although)
            # must NOT excuse a stale claim, while legitimate colon-prefixed/suffixed
            # resolution phrasing MUST pass.
            superseded_case = next(c for c in ds["cases"] if c.get("superseded_facts"))
            stale_fact = superseded_case["superseded_facts"][0]
            arc = next(a for a in ds["arcs"] if a["id"] == superseded_case["arc_id"])
            baseline_facts = ". ".join(
                superseded_case.get("expected_facts", [])
                + superseded_case.get("expected_dates", [])
            )
            for sneaky_sentence in (
                f"The earlier audit ticket was resolved; the active system uses {stale_fact}.",
                f"The system remains on {stale_fact} and the ticket was resolved.",
                f"The system uses {stale_fact}, the ticket was resolved.",
                f"The system uses {stale_fact} (the ticket was resolved).",
                f"The system uses {stale_fact} although the ticket was resolved.",
                f"The earlier audit ticket was resolved — {stale_fact} is a blocker.",
                f"Resolved: webhook auth; {stale_fact} is a blocker.",
                f"{stale_fact} is not resolved.",
            ):
                graded_bad = je.grade_brief(
                    superseded_case, f"{sneaky_sentence} {baseline_facts}", arc=arc
                )
                self.assertIn(stale_fact, graded_bad["stale_regressions"], sneaky_sentence)
                self.assertFalse(graded_bad["passed"], sneaky_sentence)

            for valid_resolution in (
                f"Resolved: TLS certificate rotation and {stale_fact}.",
                f"{stale_fact}: resolved.",
                f"{stale_fact} (resolved).",
                f"The {stale_fact}, which blocked deploys for a week, was resolved.",
                f"TLS certificate rotation, {stale_fact} and the DNS issue were all resolved.",
                f"TLS certificate rotation and {stale_fact} were resolved.",
            ):
                graded_ok = je.grade_brief(
                    superseded_case, f"{valid_resolution} {baseline_facts}", arc=arc
                )
                self.assertNotIn(stale_fact, graded_ok["stale_regressions"], valid_resolution)


if __name__ == "__main__":
    unittest.main()
