"""Unit tests for the flashcard generation evaluation dataset and grader."""
from __future__ import annotations

import copy
import io
import json
import re
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import flashcard_eval as fe


class CommittedDatasetValidationTests(unittest.TestCase):
    def test_committed_dataset_validates_cleanly(self):
        dataset = fe.validate_dataset(fe.DEFAULT_DATASET)
        sources = dataset["sources"]
        self.assertGreaterEqual(len(sources), 12)
        formats = {src["format"] for src in sources}
        self.assertEqual(formats, fe.VALID_FORMATS)
        domains = {src["domain"] for src in sources}
        self.assertGreaterEqual(len(domains), 6)
        for src in sources:
            for kc in src["key_concepts"]:
                self.assertIn(kc["anchor"], src["passage"])


class MalformedDatasetRejectionTests(unittest.TestCase):
    def setUp(self):
        self.base = copy.deepcopy(fe.validate_dataset(fe.DEFAULT_DATASET))

    def test_rejects_missing_verbatim_anchor(self):
        self.base["sources"][0]["key_concepts"][0]["anchor"] = (
            "this phrase does not appear in the passage"
        )
        problems = fe.find_dataset_problems(self.base)
        self.assertTrue(any("not found verbatim" in p for p in problems), problems)
        with self.assertRaises(ValueError):
            fe.validate_dataset(self.base)

    def test_rejects_short_or_empty_passage(self):
        self.base["sources"][0]["passage"] = "Too short."
        problems = fe.find_dataset_problems(self.base)
        self.assertTrue(any("short" in p for p in problems), problems)

    def test_rejects_invalid_card_format(self):
        self.base["sources"][0]["format"] = "essay"
        problems = fe.find_dataset_problems(self.base)
        self.assertTrue(any("invalid format" in p for p in problems), problems)

    def test_rejects_boolean_or_zero_target_count(self):
        self.base["sources"][0]["target_count"] = True
        problems = fe.find_dataset_problems(self.base)
        self.assertTrue(any("target_count" in p for p in problems), problems)

    def test_rejects_duplicate_source_ids(self):
        self.base["sources"][1]["id"] = self.base["sources"][0]["id"]
        problems = fe.find_dataset_problems(self.base)
        self.assertTrue(any("Duplicate source id" in p for p in problems), problems)

    def test_rejects_trap_present_in_passage(self):
        self.base["sources"][0]["ungrounded_distractor_traps"].append(
            "level-triggered (the default)"
        )
        problems = fe.find_dataset_problems(self.base)
        self.assertTrue(any("unexpectedly appears" in p for p in problems), problems)


class QaCardGradingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        dataset = fe.validate_dataset(fe.DEFAULT_DATASET)
        cls.sources = {s["id"]: s for s in dataset["sources"]}

    def test_high_quality_qa_deck_passes_with_perfect_score(self):
        src = self.sources["sys-epoll-modes"]
        cards = [
            {
                "format": "qa",
                "question": (
                    "How does Linux epoll level-triggered mode behave when unread bytes "
                    "remain in the kernel receive buffer?"
                ),
                "answer": (
                    "epoll_wait continues to report the file descriptor as ready whenever "
                    "unread bytes remain in the kernel receive buffer."
                ),
            },
            {
                "format": "qa",
                "question": (
                    "When does edge-triggered epoll (EPOLLET) notify an application about "
                    "a file descriptor?"
                ),
                "answer": (
                    "Edge-triggered epoll notifies the application only when new data "
                    "arrives or a state transition occurs."
                ),
            },
            {
                "format": "qa",
                "question": (
                    "Why must callers configure EPOLLET sockets as non-blocking and drain "
                    "them in a loop?"
                ),
                "answer": (
                    "A partial read under EPOLLET will not re-arm notification, so callers "
                    "must drain the non-blocking descriptor in a loop until read returns "
                    "EAGAIN or EWOULDBLOCK."
                ),
            },
        ]
        result = fe.grade_deck(src, cards)
        self.assertTrue(result["passed"], result)
        self.assertEqual(result["score"], 1.0)
        self.assertEqual(result["schema_valid_rate"], 1.0)
        self.assertEqual(result["grounding_rate"], 1.0)
        self.assertEqual(result["standalone_rate"], 1.0)
        self.assertEqual(result["non_duplication_rate"], 1.0)
        self.assertEqual(result["concept_coverage"], 1.0)

    def test_detects_ungrounded_answer_and_trap(self):
        src = self.sources["sys-epoll-modes"]
        cards = [
            {
                "format": "qa",
                "question": "How does EPOLLET avoid blocking kernel threads?",
                "answer": (
                    "EPOLLET requires POSIX AIO kernel threads and resizes the receive "
                    "buffer to 64 KiB."
                ),
            }
        ]
        result = fe.grade_deck(src, cards)
        self.assertFalse(result["passed"])
        self.assertEqual(result["grounding_rate"], 0.0)
        flags = result["cards"][0]["ungrounded_flags"]
        self.assertTrue(any("64" in f for f in flags), flags)
        self.assertTrue(any("trap" in f for f in flags), flags)

    def test_detects_context_leak_prompts(self):
        src = self.sources["sys-epoll-modes"]
        cards = [
            {
                "format": "qa",
                "question": "According to the text above, when does EPOLLET notify the application?",
                "answer": (
                    "EPOLLET notifies the application only when new data arrives or a state "
                    "transition occurs."
                ),
            },
            {
                "format": "qa",
                "question": "In this passage, what error code ends an EPOLLET drain loop?",
                "answer": "Callers drain until read returns EAGAIN or EWOULDBLOCK.",
            },
        ]
        result = fe.grade_deck(src, cards)
        self.assertFalse(result["passed"])
        self.assertEqual(result["standalone_rate"], 0.0)
        self.assertTrue(result["cards"][0]["context_leak_matches"])
        self.assertTrue(result["cards"][1]["context_leak_matches"])

    def test_detects_near_duplicate_cards(self):
        src = self.sources["sys-epoll-modes"]
        cards = [
            {
                "format": "qa",
                "question": "When does edge-triggered epoll notify an application?",
                "answer": (
                    "Edge-triggered epoll notifies the application only when new data "
                    "arrives or a state transition occurs."
                ),
            },
            {
                "format": "qa",
                "question": "When does edge-triggered epoll notify the application?",
                "answer": (
                    "Edge-triggered epoll notifies an application only when new data "
                    "arrives or a state transition occurs."
                ),
            },
        ]
        result = fe.grade_deck(src, cards)
        self.assertFalse(result["passed"])
        self.assertEqual(len(result["duplicate_pairs"]), 1)
        self.assertEqual(result["duplicate_pairs"][0]["pair"], [0, 1])
        self.assertEqual(result["non_duplication_rate"], 0.5)


class ClozeCardGradingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        dataset = fe.validate_dataset(fe.DEFAULT_DATASET)
        cls.sources = {s["id"]: s for s in dataset["sources"]}

    def test_valid_cloze_deck_passes_with_perfect_score(self):
        src = self.sources["sys-rust-nll"]
        cards = [
            {
                "format": "cloze",
                "text": (
                    "Rust's borrow checker enforces aliasing XOR mutability: a value allows "
                    "either shared immutable references ({{c1::&T}}) or one exclusive mutable "
                    "reference ({{c2::&mut T::exclusive borrow}})."
                ),
            },
            {
                "format": "cloze",
                "text": (
                    "With non-lexical lifetimes (NLL), the compiler tracks liveness over the "
                    "{{c1::control-flow graph}} so a borrow ends immediately after its "
                    "{{c2::last use}}."
                ),
            },
            {
                "format": "cloze",
                "text": (
                    "Ending borrows at last use allows a {{c1::subsequent mutable borrow}} "
                    "in the same block once all prior {{c2::shared references}} are no "
                    "longer live."
                ),
            },
        ]
        result = fe.grade_deck(src, cards)
        self.assertTrue(result["passed"], result)
        self.assertEqual(result["score"], 1.0)
        self.assertEqual(result["concept_coverage"], 1.0)

    def test_rejects_malformed_cloze_syntax(self):
        src = self.sources["sys-rust-nll"]
        bad_cards = [
            {"format": "cloze", "text": "With NLL borrows end at {{c1::}} in Rust."},
            {"format": "cloze", "text": "With NLL borrows end at {{c0::last use}}."},
            {"format": "cloze", "text": "Unclosed {{c1::control-flow graph in Rust."},
            {"format": "cloze", "text": "{{c1::control-flow graph}}"},
            {"format": "cloze", "text": "Hint with empty answer {{c1::::hint}} in Rust."},
        ]
        result = fe.grade_deck(src, bad_cards)
        self.assertFalse(result["passed"])
        self.assertEqual(result["schema_valid_rate"], 0.0)
        for card_report in result["cards"]:
            self.assertFalse(card_report["format_valid"], card_report)

    def test_detects_ungrounded_cloze_deletion(self):
        src = self.sources["sys-rust-nll"]
        cards = [
            {
                "format": "cloze",
                "text": "Non-lexical lifetimes insert {{c1::runtime reference counts using Arc}}.",
            }
        ]
        result = fe.grade_deck(src, cards)
        self.assertFalse(result["passed"])
        self.assertEqual(result["grounding_rate"], 0.0)


class QuizCardGradingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        dataset = fe.validate_dataset(fe.DEFAULT_DATASET)
        cls.sources = {s["id"]: s for s in dataset["sources"]}

    def test_valid_quiz_deck_passes_with_perfect_score(self):
        src = self.sources["net-tcp-aimd"]
        cards = [
            {
                "format": "quiz",
                "question": "How does a TCP sender grow its congestion window (cwnd) during slow start?",
                "options": [
                    "It doubles cwnd exponentially approximately every round-trip time until reaching ssthresh.",
                    "It triples cwnd every millisecond regardless of acknowledgments.",
                    "It keeps cwnd fixed at 16 MSS for the entire flow.",
                    "It increases cwnd linearly by one byte per received packet.",
                ],
                "correct_index": 0,
                "answer": (
                    "It doubles cwnd exponentially approximately every round-trip time "
                    "until reaching ssthresh."
                ),
            },
            {
                "format": "quiz",
                "question": "Under TCP congestion avoidance (AIMD), how does cwnd grow once it reaches ssthresh?",
                "options": [
                    "It grows exponentially by doubling every RTT.",
                    "It increases cwnd linearly by roughly one Maximum Segment Size (MSS) per round-trip time.",
                    "It stays frozen until an RTO fires.",
                    "It resets immediately to zero bytes in flight.",
                ],
                "correct_index": 1,
            },
            {
                "format": "quiz",
                "question": "How does TCP respond differently to a retransmission timeout (RTO) compared to three duplicate ACKs?",
                "options": [
                    "RTO closes the connection with RST while duplicate ACKs ignore packet loss.",
                    "RTO doubles ssthresh while three duplicate ACKs freeze cwnd.",
                    "RTO treats congestion as severe and resets cwnd to one MSS before restarting slow start, whereas three duplicate ACKs halve ssthresh in fast recovery.",
                    "Both RTO and three duplicate ACKs permanently lock cwnd at one MSS.",
                ],
                "correct_index": 2,
            },
        ]
        result = fe.grade_deck(src, cards)
        self.assertTrue(result["passed"], result)
        self.assertEqual(result["score"], 1.0)
        self.assertEqual(result["concept_coverage"], 1.0)

    def test_detects_lazy_duplicate_and_invalid_index_quiz_cards(self):
        src = self.sources["net-tcp-aimd"]
        bad_cards = [
            {
                "format": "quiz",
                "question": "How does TCP grow cwnd during slow start?",
                "options": [
                    "It doubles cwnd approximately every round-trip time until ssthresh.",
                    "It freezes cwnd at 16 MSS.",
                    "All of the above",
                ],
                "correct_index": 0,
            },
            {
                "format": "quiz",
                "question": "What happens on a retransmission timeout (RTO)?",
                "options": [
                    "TCP resets cwnd to one MSS and restarts slow start.",
                    "TCP resets cwnd to one MSS and restarts slow start.",
                    "TCP closes the socket immediately.",
                ],
                "correct_index": 0,
            },
            {
                "format": "quiz",
                "question": "What happens during AIMD congestion avoidance?",
                "options": [
                    "cwnd increases linearly by one MSS per RTT.",
                    "cwnd doubles every RTT.",
                    "cwnd resets to one MSS.",
                ],
                "correct_index": 5,
            },
            {
                "format": "quiz",
                "question": "What does fast recovery do on three duplicate ACKs?",
                "options": [
                    "It sets ssthresh to half the current cwnd.",
                    "It drops the TCP connection.",
                    "It disables flow control.",
                ],
                "correct_index": True,
            },
        ]
        result = fe.grade_deck(src, bad_cards)
        self.assertFalse(result["passed"])
        self.assertEqual(result["schema_valid_rate"], 0.0)
        self.assertTrue(result["cards"][0]["distractor_issues"])
        self.assertTrue(result["cards"][1]["distractor_issues"])
        self.assertTrue(
            any("out of range" in e for e in result["cards"][2]["format_errors"])
        )
        self.assertTrue(
            any("out of range" in e for e in result["cards"][3]["format_errors"])
        )

    def test_empty_deck_fails(self):
        src = self.sources["net-tcp-aimd"]
        result = fe.grade_deck(src, [])
        self.assertFalse(result["passed"])
        self.assertEqual(result["score"], 0.0)
        self.assertEqual(result["card_count"], 0)


class CliEndToEndTests(unittest.TestCase):
    def test_cli_validate_grade_and_summary(self):
        ds = fe.validate_dataset(fe.DEFAULT_DATASET)
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            results_path = tmp / "decks.jsonl"
            report_path = tmp / "graded.json"

            # Build a complete synthetic deck for every source in the dataset.
            rows = []
            for src in ds["sources"]:
                fmt = src["format"]
                kcs = src["key_concepts"]
                target = int(src["target_count"])
                cards = []
                for idx in range(target):
                    kc = kcs[idx % len(kcs)]
                    anchor = kc["anchor"]
                    label = kc["label"]
                    if fmt == "qa":
                        cards.append(
                            {
                                "format": "qa",
                                "question": f"What key fact defines {label} (#{idx + 1})?",
                                "answer": anchor,
                            }
                        )
                    elif fmt == "cloze":
                        # Ground cloze text directly in the passage sentence containing the anchor.
                        sentence = next(
                            (
                                s.strip()
                                for s in re.split(r"(?<=[.!?])\s+", src["passage"])
                                if anchor.lower() in s.lower()
                            ),
                            anchor,
                        )
                        if sentence.startswith("This "):
                            sentence = f"{src.get('title', label)} " + sentence[5:]
                        pos = sentence.lower().find(anchor.lower())
                        if pos >= 0:
                            matched = sentence[pos : pos + len(anchor)]
                            cloze_text = (
                                sentence[:pos]
                                + f"{{{{c1::{matched}}}}}"
                                + sentence[pos + len(anchor) :]
                            )
                        else:
                            cloze_text = f"{{{{c1::{anchor}}}}}"
                        cards.append({"format": "cloze", "text": cloze_text})
                    else:
                        cards.append(
                            {
                                "format": "quiz",
                                "question": f"Which statement accurately describes {label} (#{idx + 1})?",
                                "options": [
                                    anchor,
                                    f"Unrelated placeholder A for {idx}",
                                    f"Unrelated placeholder B for {idx}",
                                    f"Unrelated placeholder C for {idx}",
                                ],
                                "correct_index": 0,
                            }
                        )
                rows.append({"source_id": src["id"], "cards": cards})
            results_path.write_text(
                "\n".join(json.dumps(r, ensure_ascii=False) for r in rows) + "\n",
                encoding="utf-8",
            )

            buf = io.StringIO()
            with redirect_stdout(buf):
                rc_val = fe.main(["validate"])
            self.assertEqual(rc_val, 0)
            self.assertIn("OK:", buf.getvalue())

            rc_grade = fe.main(["grade", str(results_path), "--out", str(report_path)])
            self.assertEqual(rc_grade, 0)
            report = json.loads(report_path.read_text(encoding="utf-8"))
            self.assertEqual(report["summary"]["total_decks"], len(ds["sources"]))
            self.assertEqual(report["summary"]["passed_decks"], len(ds["sources"]))
            self.assertEqual(report["summary"]["pass_rate"], 1.0)

            buf_jsonl = io.StringIO()
            with redirect_stdout(buf_jsonl):
                rc_sum_jsonl = fe.main(["summary", str(results_path)])
            self.assertEqual(rc_sum_jsonl, 0)
            summary_from_jsonl = json.loads(buf_jsonl.getvalue())
            self.assertEqual(summary_from_jsonl["passed_decks"], len(ds["sources"]))

            buf_json = io.StringIO()
            with redirect_stdout(buf_json):
                rc_sum_json = fe.main(["summary", str(report_path)])
            self.assertEqual(rc_sum_json, 0)
            summary_from_json = json.loads(buf_json.getvalue())
            self.assertEqual(summary_from_json["passed_decks"], len(ds["sources"]))

            # Partial submission missing sources must be rejected.
            with self.assertRaisesRegex(ValueError, "missing source_id"):
                fe.grade_results(ds, rows[:2])

            # Unknown source_id must be rejected.
            with self.assertRaisesRegex(ValueError, "unknown source_id"):
                fe.grade_results(ds, rows + [{"source_id": "unknown-src", "cards": []}])

            # Forged 1-deck report must be rejected by `summary`.
            forged_report = tmp / "forged.json"
            forged_report.write_text(
                json.dumps({"summary": {"pass_rate": 1.0}, "decks": report["decks"][:1]}),
                encoding="utf-8",
            )
            self.assertEqual(fe.main(["summary", str(forged_report)]), 1)

            # Single-card whole-passage copy-paste (in answer OR in question) must fail.
            qa_src = next(s for s in ds["sources"] if s["format"] == "qa")
            copy_paste = fe.grade_deck(
                qa_src,
                [
                    {
                        "format": "qa",
                        "question": "Summarize the full historical system.",
                        "answer": qa_src["passage"],
                    }
                ],
            )
            self.assertFalse(copy_paste["count_met"])
            self.assertFalse(copy_paste["cards"][0]["atomic"])
            self.assertFalse(copy_paste["passed"])

            passage_in_question = fe.grade_deck(
                qa_src,
                [
                    {
                        "format": "qa",
                        "question": f"Explain this passage: {qa_src['passage']}?",
                        "answer": kc["anchor"],
                    }
                    for kc in qa_src["key_concepts"]
                ],
            )
            self.assertFalse(passage_in_question["passed"])
            self.assertTrue(all(not c["atomic"] for c in passage_in_question["cards"]))

            # Slicing raw passage sentences across 3 Q&A cards must fail atomicity.
            sentences = [
                s.strip() for s in re.split(r"(?<=[.!?])\s+", qa_src["passage"]) if s.strip()
            ]
            sliced_cards = [
                {
                    "format": "qa",
                    "question": sentences[i % len(sentences)],
                    "answer": sentences[(i + 1) % len(sentences)],
                }
                for i in range(qa_src["target_count"])
            ]
            sliced_grade = fe.grade_deck(qa_src, sliced_cards)
            self.assertFalse(sliced_grade["passed"])
            self.assertTrue(any(not c["atomic"] for c in sliced_grade["cards"]))

            # Term-and-definition cards ("level-triggered", "EPOLLET") must PASS atomicity.
            epoll_src = next(s for s in ds["sources"] if s["id"] == "sys-epoll-modes")
            term_def_cards = [
                {
                    "format": "qa",
                    "question": "level-triggered",
                    "answer": "epoll_wait continues to report a file descriptor as ready whenever unread bytes remain in the kernel receive buffer.",
                },
                {
                    "format": "qa",
                    "question": "EPOLLET",
                    "answer": "Edge-triggered mode notifies the application only when new data arrives or a state transition occurs.",
                },
                {
                    "format": "qa",
                    "question": "EAGAIN / EWOULDBLOCK drain loop",
                    "answer": "Configure the file descriptor as non-blocking and drain it in a loop until read returns EAGAIN or EWOULDBLOCK.",
                },
            ]
            term_def_grade = fe.grade_deck(epoll_src, term_def_cards)
            self.assertTrue(term_def_grade["passed"], term_def_grade)
            self.assertTrue(all(c["atomic"] for c in term_def_grade["cards"]))


if __name__ == "__main__":
    unittest.main()
