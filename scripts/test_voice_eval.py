"""Unit tests for the offline voice pipeline eval suite (STT WER/CER & TTS chunking)."""
from __future__ import annotations

import copy
import io
import json
from contextlib import redirect_stdout
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))

import voice_eval

ROOT = Path(__file__).resolve().parents[1]
DATASET_PATH = ROOT / "evals" / "voice" / "cases-v1.json"


class CommittedDatasetTests(unittest.TestCase):
    def test_committed_dataset_validates_cleanly(self):
        self.assertEqual(voice_eval.validate_dataset(DATASET_PATH), [])

    def test_committed_dataset_sizes_and_categories(self):
        data = voice_eval.load_dataset(DATASET_PATH)
        stt = data["stt_cases"]
        tts = data["tts_chunking_cases"]
        self.assertGreaterEqual(len(stt), 16)
        self.assertGreaterEqual(len(tts), 16)
        self.assertEqual({c["category"] for c in stt}, set(voice_eval.VALID_STT_CATEGORIES))
        self.assertEqual({c["category"] for c in tts}, set(voice_eval.VALID_TTS_CATEGORIES))

    def test_baseline_tts_chunker_passes_all_committed_tts_cases(self):
        data = voice_eval.load_dataset(DATASET_PATH)
        for case in data["tts_chunking_cases"]:
            chunks = voice_eval.baseline_tts_chunks(
                case["markdown"],
                max_chars=case["max_chunk_chars"],
            )
            grade = voice_eval.grade_tts_chunks(case, chunks)
            self.assertTrue(
                grade["passed"],
                msg=f"{case['id']} failed baseline chunking: {grade}",
            )


class WerCerMathTests(unittest.TestCase):
    def test_wer_identical_and_punctuation_normalized(self):
        self.assertEqual(voice_eval.wer("Hello, world!", "hello world"), 0.0)
        self.assertEqual(voice_eval.wer("Run --no-bundle on v1.0.0.", "run --no-bundle on v1.0.0"), 0.0)

    def test_wer_substitution_insertion_deletion(self):
        self.assertAlmostEqual(voice_eval.wer("one two three four", "one two five four"), 0.25)
        self.assertAlmostEqual(voice_eval.wer("one two", "one two three"), 0.5)
        self.assertAlmostEqual(voice_eval.wer("one two three", "one two"), 1.0 / 3.0)

    def test_wer_empty_edge_cases(self):
        self.assertEqual(voice_eval.wer("", ""), 0.0)
        self.assertEqual(voice_eval.wer("...", "   "), 0.0)
        self.assertEqual(voice_eval.wer("", "extra"), 1.0)
        self.assertEqual(voice_eval.wer("expected", ""), 1.0)

    def test_cer_exact_math_and_empty_edge_cases(self):
        self.assertEqual(voice_eval.cer("HashMap", "hashmap"), 0.0)
        self.assertAlmostEqual(voice_eval.cer("cat", "cut"), 1.0 / 3.0)
        self.assertAlmostEqual(voice_eval.cer("abc", "abcd"), 1.0 / 3.0)
        self.assertAlmostEqual(voice_eval.cer("abcd", "abc"), 0.25)
        self.assertEqual(voice_eval.cer("", ""), 0.0)
        self.assertEqual(voice_eval.cer("", "a"), 1.0)
        self.assertEqual(voice_eval.cer("a", ""), 1.0)


class SttGradingTests(unittest.TestCase):
    def test_technical_term_recall_canonical_equivalents_and_boundaries(self):
        terms = ["HashMap", "async fn", "6.4%", "--no-bundle"]
        equivalents = {"HashMap": ["hash map"], "async fn": ["async function"]}

        exact = voice_eval.technical_term_recall(
            terms,
            "Use HashMap in an async fn with 6.4% and --no-bundle.",
            equivalents,
        )
        self.assertEqual(exact["recall"], 1.0)
        self.assertEqual(exact["missed"], [])

        spoken = voice_eval.technical_term_recall(
            terms,
            "Use a hash map inside an async function with 6.4% and --no-bundle.",
            equivalents,
        )
        self.assertEqual(spoken["recall"], 1.0)

        boundary_miss = voice_eval.technical_term_recall(
            ["HashMap", "6.4%"],
            "SuperHashMap recorded 16.4% overhead.",
        )
        self.assertEqual(boundary_miss["recall"], 0.0)
        self.assertEqual(boundary_miss["missed"], ["HashMap", "6.4%"])

    def test_grade_stt_passes_accurate_transcript_and_catches_errors(self):
        data = voice_eval.load_dataset(DATASET_PATH)
        case = next(c for c in data["stt_cases"] if c["id"] == "stt-rust-01")

        good = voice_eval.grade_stt(case, case["reference"])
        self.assertTrue(good["passed"])
        self.assertEqual(good["wer"], 0.0)
        self.assertEqual(good["cer"], 0.0)
        self.assertEqual(good["term_recall"], 1.0)

        garbled = voice_eval.grade_stt(
            case,
            "Store the session tokens inside a hash map and launch the worker.",
        )
        self.assertFalse(garbled["passed"])
        self.assertIn("wer_exceeds_threshold", garbled["failures"])
        self.assertIn("low_technical_term_recall", garbled["failures"])

        looped = voice_eval.grade_stt(
            case,
            "Store the session tokens " * 20,
        )
        self.assertFalse(looped["passed"])
        self.assertIn("repetition_loop_detected", looped["failures"])


class TtsChunkGradingTests(unittest.TestCase):
    def setUp(self):
        data = voice_eval.load_dataset(DATASET_PATH)
        self.cases = {c["id"]: c for c in data["tts_chunking_cases"]}

    def test_broken_decimal_is_detected(self):
        case = self.cases["tts-dec-01"]
        bad_chunks = [
            "Pi is approximately 3.",
            "14159, while the threshold stays at 0.05 across every run.",
            "Latency remained 2.45 ms on average.",
        ]
        grade = voice_eval.grade_tts_chunks(case, bad_chunks)
        self.assertFalse(grade["passed"])
        self.assertIn("broken_decimals", grade["failures"])
        self.assertIn("broken_protected_tokens", grade["failures"])
        self.assertIn("3.14159", grade["broken_protected_tokens"])

    def test_broken_abbreviations_are_detected(self):
        case = self.cases["tts-abbr-01"]
        bad_chunks = [
            "Dr.",
            "Smith and Prof. Lin reviewed the results with Ms. Chen yesterday.",
            "Their note confirmed the dosage schedule.",
        ]
        grade = voice_eval.grade_tts_chunks(case, bad_chunks)
        self.assertFalse(grade["passed"])
        self.assertIn("broken_abbreviations", grade["failures"])
        self.assertIn("broken_protected_tokens", grade["failures"])
        self.assertIn("Dr. Smith", grade["broken_protected_tokens"])

        us_case = self.cases["tts-abbr-03"]
        bad_us = [
            "The U.S.",
            "regulatory filing cites J. R. R. Tolkien as a mock author, approx. 40 pages long.",
            "See cf. section four for details.",
        ]
        us_grade = voice_eval.grade_tts_chunks(us_case, bad_us)
        self.assertFalse(us_grade["passed"])
        self.assertIn("broken_abbreviations", us_grade["failures"])
        self.assertIn("U.S. regulatory", us_grade["broken_protected_tokens"])

    def test_leaked_citations_markdown_and_urls_are_detected(self):
        cite_case = self.cases["tts-cite-01"]
        leaked_cite = [
            "Spaced repetition improves long-term retention [s1], especially when paired with active recall.",
            "See the summary for protocol details.",
        ]
        grade = voice_eval.grade_tts_chunks(cite_case, leaked_cite)
        self.assertFalse(grade["passed"])
        self.assertIn("leaked_markdown_or_citation_syntax", grade["failures"])
        self.assertIn("forbidden:[s1]", grade["leaked_syntax"])
        self.assertIn("pattern:citation_marker", grade["leaked_syntax"])

        fmt_case = self.cases["tts-fmt-01"]
        leaked_md = [
            "**Important:** prefer incremental indexing over full rebuilds.",
            "Retrieval beats rereading in controlled trials.",
            "The curve follows while tickets cost $5 and $10.",
        ]
        md_grade = voice_eval.grade_tts_chunks(fmt_case, leaked_md)
        self.assertFalse(md_grade["passed"])
        self.assertIn("leaked_markdown_or_citation_syntax", md_grade["failures"])

    def test_oversized_empty_dropped_prose_and_code_only_cases(self):
        long_case = self.cases["tts-long-01"]
        oversized_grade = voice_eval.grade_tts_chunks(long_case, [long_case["markdown"]])
        self.assertFalse(oversized_grade["passed"])
        self.assertIn("oversized_chunks", oversized_grade["failures"])

        dec_case = self.cases["tts-dec-01"]
        empty_chunk_grade = voice_eval.grade_tts_chunks(
            dec_case,
            [
                "Pi is approximately 3.14159, while the threshold stays at 0.05 across every run.",
                "   ",
                "Latency remained 2.45 ms on average.",
            ],
        )
        self.assertFalse(empty_chunk_grade["passed"])
        self.assertIn("empty_chunks_present", empty_chunk_grade["failures"])

        dropped_grade = voice_eval.grade_tts_chunks(
            dec_case,
            ["Pi is approximately 3.14159, while the threshold stays at 0.05 across every run."],
        )
        self.assertFalse(dropped_grade["passed"])
        self.assertIn("dropped_prose", dropped_grade["failures"])
        self.assertIn("2.45 ms", dropped_grade["missing_prose"])

        code_only = self.cases["tts-code-03"]
        self.assertTrue(voice_eval.grade_tts_chunks(code_only, [])["passed"])
        self.assertFalse(voice_eval.grade_tts_chunks(code_only, ["export const answer = 42;"])["passed"])


class ValidationErrorTests(unittest.TestCase):
    def test_missing_stt_term_in_reference_is_rejected(self):
        data = copy.deepcopy(voice_eval.load_dataset(DATASET_PATH))
        data["stt_cases"][0]["technical_terms"].append("NonExistentSymbol")
        problems = voice_eval.validate_dataset(data)
        self.assertTrue(any("not found in reference" in p for p in problems))

    def test_duplicate_ids_and_invalid_tts_constraints_are_rejected(self):
        data = copy.deepcopy(voice_eval.load_dataset(DATASET_PATH))
        data["stt_cases"][1]["id"] = data["stt_cases"][0]["id"]
        data["tts_chunking_cases"][0]["protected_tokens"].append("9.99999")
        data["tts_chunking_cases"][1]["max_chunk_chars"] = 0
        problems = voice_eval.validate_dataset(data)
        self.assertTrue(any("duplicate stt case id" in p for p in problems))
        self.assertTrue(any("missing from markdown" in p for p in problems))
        self.assertTrue(any("positive integer" in p for p in problems))


class CliTests(unittest.TestCase):
    def test_cli_validate_grade_stt_grade_tts_and_summary(self):
        data = voice_eval.load_dataset(DATASET_PATH)
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            stt_jsonl = tmp / "stt.jsonl"
            tts_jsonl = tmp / "tts.jsonl"
            stt_report = tmp / "stt-report.json"
            tts_report = tmp / "tts-report.json"

            stt_rows = [
                {"case_id": c["id"], "transcript": c["reference"]}
                for c in data["stt_cases"]
            ]
            stt_jsonl.write_text(
                "\n".join(json.dumps(r) for r in stt_rows) + "\n",
                encoding="utf-8",
            )

            tts_rows = [
                {
                    "case_id": c["id"],
                    "chunks": voice_eval.baseline_tts_chunks(c["markdown"], max_chars=c["max_chunk_chars"]),
                }
                for c in data["tts_chunking_cases"]
            ]
            tts_jsonl.write_text(
                "\n".join(json.dumps(r) for r in tts_rows) + "\n",
                encoding="utf-8",
            )

            val_buf = io.StringIO()
            with redirect_stdout(val_buf):
                self.assertEqual(voice_eval.main(["validate", "--dataset", str(DATASET_PATH)]), 0)
            self.assertIn("OK:", val_buf.getvalue())

            self.assertEqual(
                voice_eval.main(
                    [
                        "grade-stt",
                        str(stt_jsonl),
                        "--dataset",
                        str(DATASET_PATH),
                        "--out",
                        str(stt_report),
                    ]
                ),
                0,
            )
            self.assertEqual(
                voice_eval.main(
                    [
                        "grade-tts",
                        str(tts_jsonl),
                        "--dataset",
                        str(DATASET_PATH),
                        "--out",
                        str(tts_report),
                    ]
                ),
                0,
            )

            stt_sum_buf = io.StringIO()
            with redirect_stdout(stt_sum_buf):
                self.assertEqual(voice_eval.main(["summary", str(stt_report)]), 0)
            stt_summary = json.loads(stt_sum_buf.getvalue())
            self.assertEqual(stt_summary["mode"], "stt")
            self.assertEqual(stt_summary["mean_wer"], 0.0)
            self.assertEqual(stt_summary["pass_rate"], 1.0)

            tts_sum_buf = io.StringIO()
            with redirect_stdout(tts_sum_buf):
                self.assertEqual(voice_eval.main(["summary", str(tts_report)]), 0)
            tts_summary = json.loads(tts_sum_buf.getvalue())
            self.assertEqual(tts_summary["mode"], "tts")
            self.assertEqual(tts_summary["pass_rate"], 1.0)

            # Partial STT / TTS files missing dataset cases must be rejected.
            partial_stt = tmp / "partial-stt.jsonl"
            partial_stt.write_text(json.dumps(stt_rows[0]) + "\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "missing case_id"):
                voice_eval.grade_stt_jsonl(partial_stt, DATASET_PATH)

            partial_tts = tmp / "partial-tts.jsonl"
            partial_tts.write_text(json.dumps(tts_rows[0]) + "\n", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "missing case_id"):
                voice_eval.grade_tts_jsonl(partial_tts, DATASET_PATH)

            # Forged 1-case report must be rejected by `summary`.
            forged_tts = tmp / "forged-tts.json"
            full_tts_report = json.loads(tts_report.read_text(encoding="utf-8"))
            forged_tts.write_text(
                json.dumps(
                    {
                        "mode": "tts",
                        "summary": {"pass_rate": 1.0},
                        "grades": full_tts_report["grades"][:1],
                    }
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "missing case_id"):
                voice_eval.main(["summary", str(forged_tts), "--dataset", str(DATASET_PATH)])

            # Splitting after standalone "No." before a new sentence must PASS,
            # while splitting "No." before a digit ("No. | 42") must FAIL.
            sentence_no_case = {
                "id": "tts-no-sentence",
                "category": "abbreviations",
                "markdown": "He said No. She said yes.",
                "max_chunk_chars": 220,
                "expected_prose_phrases": ["He said No.", "She said yes."],
                "protected_tokens": [],
                "forbidden_in_chunks": [],
            }
            ok_no = voice_eval.grade_tts_chunks(
                sentence_no_case, ["He said No.", "She said yes."]
            )
            self.assertTrue(ok_no["passed"], ok_no)
            self.assertEqual(ok_no["broken_abbreviations"], [])

            broken_num_no = voice_eval.grade_tts_chunks(
                {
                    "id": "tts-no-digit",
                    "category": "abbreviations",
                    "markdown": "See Issue No. 42 for details.",
                    "max_chunk_chars": 220,
                    "expected_prose_phrases": ["Issue No. 42"],
                    "protected_tokens": ["No. 42"],
                    "forbidden_in_chunks": [],
                },
                ["See Issue No.", "42 for details."],
            )
            self.assertFalse(broken_num_no["passed"])
            self.assertTrue(broken_num_no["broken_abbreviations"])


if __name__ == "__main__":
    unittest.main()
