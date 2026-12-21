#!/usr/bin/env python3
"""Validate and grade flashcard generation & study recall evaluation suites.

Commands:
  validate [--dataset PATH]
  grade RESULTS.jsonl [--dataset PATH] [--out OUT.json]
  summary RESULTS.jsonl [--dataset PATH]
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from collections import defaultdict
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import eval_common

DEFAULT_DATASET = (
    Path(__file__).resolve().parents[1]
    / "evals"
    / "study"
    / "flashcard-sources-v1.json"
)

VALID_FORMATS = {"qa", "cloze", "quiz"}
FORMAT_ALIASES = {
    "qa": "qa",
    "question_answer": "qa",
    "cloze": "cloze",
    "quiz": "quiz",
    "multiple_choice": "quiz",
}

CLOZE_VALID_RE = re.compile(r"\{\{c([1-9]\d*)::([^{}]+?)\}\}")
CLOZE_BRACE_RE = re.compile(r"\{\{|\}\}")

TOKEN_RE = re.compile(r"[^\W_]+")
NUMBER_RE = re.compile(r"(?<![a-z0-9])\d+(?:,\d{3})*(?:\.\d+)?(?![a-z0-9])")

WORD_UNITS = {
    "zero": 0, "one": 1, "two": 2, "three": 3, "four": 4,
    "five": 5, "six": 6, "seven": 7, "eight": 8, "nine": 9,
    "ten": 10, "eleven": 11, "twelve": 12, "thirteen": 13, "fourteen": 14,
    "fifteen": 15, "sixteen": 16, "seventeen": 17, "eighteen": 18, "nineteen": 19,
}
WORD_TENS = {
    "twenty": 20, "thirty": 30, "forty": 40, "fifty": 50,
    "sixty": 60, "seventy": 70, "eighty": 80, "ninety": 90,
}
COMPOUND_WORD_NUMBER_RE = re.compile(
    r"\b(" + "|".join(WORD_TENS) + r")-(" + "|".join(k for k, v in WORD_UNITS.items() if 1 <= v <= 9) + r")\b"
)

STOPWORDS = {
    "a", "about", "after", "all", "also", "an", "and", "another", "any", "are",
    "as", "at", "be", "because", "been", "before", "being", "between", "both",
    "but", "by", "can", "could", "did", "do", "does", "during", "each", "even",
    "for", "from", "had", "has", "have", "how", "i", "if", "in", "into", "is",
    "it", "its", "just", "may", "might", "more", "most", "must", "no", "nor",
    "not", "of", "on", "once", "only", "onto", "or", "other", "over", "own",
    "rather", "same", "should", "so", "some", "still", "such", "than", "that",
    "the", "their", "them", "then", "these", "they", "this", "those", "through",
    "to", "too", "under", "until", "use", "used", "using", "very", "was", "were",
    "what", "when", "where", "which", "while", "who", "whom", "why", "will",
    "with", "within", "without", "would",
}

CONTEXT_LEAK_PATTERNS = [
    re.compile(
        r"\baccording\s+to\s+the\s+(?:text|passage|excerpt|article|document|source|author|reading)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\bin\s+(?:this|the)\s+(?:text|passage|excerpt|article|document|paragraph|section|reading)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\b(?:the\s+)?(?:text|passage|excerpt|article|document|author)\s+"
        r"(?:above|below|states|says|mentions|describes|notes|explains|argues|highlights)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\b(?:mentioned|stated|described|noted|shown|discussed|given|listed)\s+"
        r"(?:above|earlier|previously|before|here)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\b(?:as\s+noted\s+above|as\s+stated\s+above|as\s+mentioned\s+earlier|"
        r"from\s+the\s+passage|based\s+on\s+the\s+passage|based\s+on\s+the\s+text)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\bthe\s+(?:above|preceding|foregoing)\s+"
        r"(?:text|passage|paragraph|section|example|excerpt)\b",
        re.IGNORECASE,
    ),
]

LAZY_DISTRACTOR_PATTERNS = [
    re.compile(r"\ball\s+of\s+the\s+above\b", re.IGNORECASE),
    re.compile(r"\bnone\s+of\s+the\s+above\b", re.IGNORECASE),
    re.compile(r"\ball\s+of\s+these\b", re.IGNORECASE),
    re.compile(r"\bnone\s+of\s+these\b", re.IGNORECASE),
    re.compile(r"\bboth\s+[a-d]\s+and\s+[a-d]\b", re.IGNORECASE),
    re.compile(r"^[a-d]\s+and\s+[a-d]$", re.IGNORECASE),
    re.compile(r"\b(?:all|none)\s+(?:are\s+correct|apply)\b", re.IGNORECASE),
    re.compile(r"^(?:n/?a|\?|\.{2,}|option\s+[a-d0-9]+|choice\s+[a-d0-9]+)$", re.IGNORECASE),
]


def _normalize(text: str) -> str:
    return re.sub(r"\s+", " ", text).strip().lower()


def _stem(token: str) -> str:
    if not token.isalpha() or len(token) < 5:
        return token
    if token.endswith("ies") and len(token) > 5:
        return token[:-3] + "y"
    if token.endswith("ing") and len(token) > 6:
        return token[:-3]
    if token.endswith("ed") and len(token) > 5:
        return token[:-2]
    if token.endswith("es") and len(token) > 5 and token[-3] in "sxz":
        return token[:-2]
    if token.endswith("s") and not token.endswith(("ss", "us", "is")):
        return token[:-1]
    return token


def _content_tokens(text: str) -> set[str]:
    tokens: set[str] = set()
    for raw in TOKEN_RE.findall(text.lower()):
        if raw in STOPWORDS:
            continue
        stemmed = _stem(raw)
        if stemmed and stemmed not in STOPWORDS:
            tokens.add(stemmed)
    return tokens


def _numeric_tokens(text: str, include_word_numbers: bool = False) -> set[str]:
    lowered = text.lower()
    nums = {m.replace(",", "") for m in NUMBER_RE.findall(lowered)}
    if include_word_numbers:
        for tens_word, unit_word in COMPOUND_WORD_NUMBER_RE.findall(lowered):
            nums.add(str(WORD_TENS[tens_word] + WORD_UNITS[unit_word]))
        words = TOKEN_RE.findall(lowered)
        for word in words:
            if word in WORD_UNITS:
                nums.add(str(WORD_UNITS[word]))
            elif word in WORD_TENS:
                nums.add(str(WORD_TENS[word]))
    return nums


def _jaccard(a: set[str], b: set[str]) -> float:
    if not a and not b:
        return 0.0
    union = a | b
    if not union:
        return 0.0
    return len(a & b) / len(union)


def _strip_cloze_markup(text: str) -> str:
    def _replace(match: re.Match[str]) -> str:
        body = match.group(2)
        deletion = body.split("::", 1)[0].strip()
        return deletion

    return CLOZE_VALID_RE.sub(_replace, text)


def _extract_cloze_deletions(text: str) -> tuple[list[str], list[str]]:
    """Return (deletions, errors) for a cloze card prompt."""
    errors: list[str] = []
    deletions: list[str] = []
    matches = list(CLOZE_VALID_RE.finditer(text))
    if not matches:
        errors.append("cloze card must contain at least one well-formed {{cN::...}} deletion")
        return deletions, errors

    for match in matches:
        body = match.group(2)
        deletion = body.split("::", 1)[0].strip()
        if not deletion:
            errors.append("cloze deletion text cannot be empty")
        else:
            deletions.append(deletion)

    residual = CLOZE_VALID_RE.sub("", text)
    if CLOZE_BRACE_RE.search(residual):
        errors.append("malformed cloze syntax (unclosed or invalid {{...}} tag)")

    residual_words = TOKEN_RE.findall(residual)
    if len(residual_words) < 2:
        errors.append("cloze card lacks surrounding context outside deletions")

    return deletions, errors


def find_dataset_problems(data: Any) -> list[str]:
    """Return a list of schema and anchor errors in a flashcard sources dataset."""
    problems: list[str] = []
    if not isinstance(data, dict):
        return ["Dataset root must be a JSON object"]

    if data.get("schema_version") != 1:
        problems.append(f"Unsupported schema_version: {data.get('schema_version')!r}")

    sources = data.get("sources")
    if not isinstance(sources, list) or not sources:
        problems.append("Dataset must contain a non-empty 'sources' list")
        return problems

    seen_ids: set[str] = set()
    for idx, source in enumerate(sources):
        if not isinstance(source, dict):
            problems.append(f"sources[{idx}] must be an object")
            continue
        source_id = source.get("id")
        if not isinstance(source_id, str) or not source_id.strip():
            problems.append(f"sources[{idx}] missing non-empty string 'id'")
            continue
        if source_id in seen_ids:
            problems.append(f"Duplicate source id: {source_id!r}")
            continue
        seen_ids.add(source_id)

        for req in ("domain", "title", "passage"):
            if not isinstance(source.get(req), str) or not source[req].strip():
                problems.append(f"Source {source_id!r} missing non-empty string '{req}'")

        fmt = source.get("format")
        if fmt not in VALID_FORMATS:
            problems.append(
                f"Source {source_id!r} has invalid format {fmt!r}; "
                f"expected one of {sorted(VALID_FORMATS)}"
            )

        target_count = source.get("target_count")
        if (
            isinstance(target_count, bool)
            or not isinstance(target_count, int)
            or target_count < 1
        ):
            problems.append(
                f"Source {source_id!r} 'target_count' must be a positive integer"
            )

        passage = source.get("passage", "")
        if isinstance(passage, str) and len(passage.strip()) < 80:
            problems.append(f"Source {source_id!r} passage is unexpectedly short (< 80 chars)")

        key_concepts = source.get("key_concepts")
        if not isinstance(key_concepts, list) or not key_concepts:
            problems.append(f"Source {source_id!r} must have a non-empty 'key_concepts' list")
        else:
            seen_kc_ids: set[str] = set()
            for kc_idx, kc in enumerate(key_concepts):
                label = f"Source {source_id!r} key_concepts[{kc_idx}]"
                if not isinstance(kc, dict):
                    problems.append(f"{label} must be an object")
                    continue
                kc_id = kc.get("id")
                if not isinstance(kc_id, str) or not kc_id.strip():
                    problems.append(f"{label} missing non-empty string 'id'")
                elif kc_id in seen_kc_ids:
                    problems.append(f"Source {source_id!r} duplicate key_concept id {kc_id!r}")
                else:
                    seen_kc_ids.add(kc_id)
                for req in ("label", "anchor"):
                    if not isinstance(kc.get(req), str) or not kc[req].strip():
                        problems.append(f"{label} missing non-empty string '{req}'")
                anchor = kc.get("anchor")
                if (
                    isinstance(anchor, str)
                    and anchor.strip()
                    and isinstance(passage, str)
                    and anchor not in passage
                ):
                    problems.append(
                        f"Source {source_id!r} key_concept {kc_id!r} anchor {anchor!r} "
                        f"not found verbatim in passage"
                    )

        traps = source.get("ungrounded_distractor_traps")
        if not isinstance(traps, list) or not traps:
            problems.append(
                f"Source {source_id!r} must have a non-empty 'ungrounded_distractor_traps' list"
            )
        else:
            passage_norm = _normalize(passage) if isinstance(passage, str) else ""
            for t_idx, trap in enumerate(traps):
                if not isinstance(trap, str) or not trap.strip():
                    problems.append(
                        f"Source {source_id!r} ungrounded_distractor_traps[{t_idx}] "
                        f"must be a non-empty string"
                    )
                elif _normalize(trap) in passage_norm:
                    problems.append(
                        f"Source {source_id!r} trap {trap!r} unexpectedly appears in passage"
                    )

    return problems


def validate_dataset(path: str | Path | dict[str, Any]) -> dict[str, Any]:
    """Load and validate a flashcard sources dataset, raising ValueError if invalid."""
    if isinstance(path, dict):
        data = path
    else:
        raw = Path(path).read_text(encoding="utf-8")
        try:
            data = json.loads(raw)
        except json.JSONDecodeError as exc:
            raise ValueError(f"Invalid JSON in {path}: {exc}") from exc

    problems = find_dataset_problems(data)
    if problems:
        raise ValueError("Dataset validation failed:\n- " + "\n- ".join(problems))
    return data


def _validate_card_format(
    card: Any, expected_format: str
) -> tuple[str, str, str, list[str], list[str]]:
    """Validate card structure and return (prompt_plain, answer_text, explanation, format_errors, distractor_issues)."""
    if not isinstance(card, dict):
        return "", "", "", ["card must be a JSON object"], []

    format_errors: list[str] = []
    distractor_issues: list[str] = []

    raw_fmt = card.get("format")
    if raw_fmt is not None:
        mapped = FORMAT_ALIASES.get(str(raw_fmt).strip().lower())
        if mapped != expected_format:
            format_errors.append(
                f"card format {raw_fmt!r} does not match expected format {expected_format!r}"
            )

    explanation = str(card.get("explanation", "") or "").strip()

    if expected_format == "qa":
        question = card.get("question")
        if question is None:
            question = card.get("prompt")
        answer = card.get("answer")
        if not isinstance(question, str) or not question.strip():
            format_errors.append("qa card missing non-empty 'question'")
            question = ""
        if not isinstance(answer, str) or not answer.strip():
            format_errors.append("qa card missing non-empty 'answer'")
            answer = ""
        if question.strip() and answer.strip() and _normalize(question) == _normalize(answer):
            format_errors.append("qa card answer identically echoes the question")
        return question.strip(), answer.strip(), explanation, format_errors, distractor_issues

    if expected_format == "cloze":
        text = card.get("text")
        if text is None:
            text = card.get("prompt", card.get("question"))
        if not isinstance(text, str) or not text.strip():
            format_errors.append("cloze card missing non-empty 'text'")
            return "", "", explanation, format_errors, distractor_issues

        deletions, cloze_errors = _extract_cloze_deletions(text)
        format_errors.extend(cloze_errors)
        plain = _strip_cloze_markup(text).strip()
        derived_answer = "; ".join(deletions)
        explicit_answer = card.get("answer")
        if isinstance(explicit_answer, str) and explicit_answer.strip() and deletions:
            exp_norm = _normalize(explicit_answer)
            if not any(_normalize(d) in exp_norm for d in deletions):
                format_errors.append(
                    "cloze card explicit 'answer' does not match its cloze deletion(s)"
                )
        return plain, derived_answer, explanation, format_errors, distractor_issues

    if expected_format == "quiz":
        question = card.get("question")
        if question is None:
            question = card.get("prompt")
        if not isinstance(question, str) or not question.strip():
            format_errors.append("quiz card missing non-empty 'question'")
            question = ""

        options = card.get("options")
        if options is None:
            options = card.get("choices")
        if not isinstance(options, list) or len(options) < 3:
            format_errors.append("quiz card must provide at least 3 options")
            return question.strip(), "", explanation, format_errors, distractor_issues

        cleaned_options: list[str] = []
        norm_options: list[str] = []
        for opt_idx, opt in enumerate(options):
            if not isinstance(opt, str) or not opt.strip():
                format_errors.append(f"quiz option[{opt_idx}] must be a non-empty string")
                cleaned_options.append("")
                norm_options.append("")
            else:
                cleaned_options.append(opt.strip())
                norm_options.append(_normalize(opt))

        non_empty_norms = [n for n in norm_options if n]
        if len(set(non_empty_norms)) != len(non_empty_norms):
            msg = "quiz options must be case-insensitively unique"
            format_errors.append(msg)
            distractor_issues.append(msg)

        correct_index = card.get("correct_index")
        if (
            isinstance(correct_index, bool)
            or not isinstance(correct_index, int)
            or correct_index < 0
            or correct_index >= len(cleaned_options)
        ):
            format_errors.append(
                f"quiz card 'correct_index' {correct_index!r} out of range for {len(cleaned_options)} options"
            )
            return question.strip(), "", explanation, format_errors, distractor_issues

        correct_option = cleaned_options[correct_index]
        explicit_answer = card.get("answer")
        if isinstance(explicit_answer, str) and explicit_answer.strip():
            if _normalize(explicit_answer) != _normalize(correct_option):
                format_errors.append(
                    "quiz card 'answer' does not match options[correct_index]"
                )

        # Distractor quality checks
        correct_tokens = _content_tokens(correct_option)
        distractor_tokens: list[tuple[int, set[str]]] = []
        for opt_idx, opt_text in enumerate(cleaned_options):
            if opt_idx == correct_index or not opt_text:
                continue
            for pat in LAZY_DISTRACTOR_PATTERNS:
                if pat.search(opt_text):
                    issue = f"lazy/meta distractor at option[{opt_idx}]: {opt_text!r}"
                    distractor_issues.append(issue)
                    format_errors.append(issue)
                    break
            opt_toks = _content_tokens(opt_text)
            if (
                len(opt_toks) >= 3
                and len(correct_tokens) >= 3
                and _jaccard(opt_toks, correct_tokens) >= 0.85
            ):
                issue = f"distractor at option[{opt_idx}] near-duplicates correct answer"
                distractor_issues.append(issue)
                format_errors.append(issue)
            for prev_idx, prev_toks in distractor_tokens:
                if (
                    len(opt_toks) >= 3
                    and len(prev_toks) >= 3
                    and _jaccard(opt_toks, prev_toks) >= 0.85
                ):
                    issue = (
                        f"distractor at option[{opt_idx}] near-duplicates option[{prev_idx}]"
                    )
                    distractor_issues.append(issue)
                    format_errors.append(issue)
            distractor_tokens.append((opt_idx, opt_toks))

        return question.strip(), correct_option, explanation, format_errors, distractor_issues

    return "", "", explanation, [f"unsupported format {expected_format!r}"], []


def _check_grounding(
    answer_text: str,
    full_statement: str,
    explanation: str,
    passage: str,
    traps: list[str],
    expected_format: str,
) -> tuple[bool, float, list[str]]:
    """Return (grounded, token_support, ungrounded_flags) against the source passage."""
    flags: list[str] = []
    passage_tokens = _content_tokens(passage)
    passage_numbers = _numeric_tokens(passage, include_word_numbers=True)
    answer_tokens = _content_tokens(answer_text)

    if not answer_tokens:
        return False, 0.0, ["answer contains no content tokens"]

    # 1. Check ungrounded distractor traps against answer + full cloze + explanation
    check_blob = " ".join(
        part
        for part in (
            answer_text,
            full_statement if expected_format == "cloze" else "",
            explanation,
        )
        if part
    )
    check_norm = _normalize(check_blob)
    check_tokens = _content_tokens(check_blob)

    for trap in traps:
        trap_norm = _normalize(trap)
        if trap_norm and trap_norm in check_norm:
            flags.append(f"matches ungrounded trap: {trap!r}")
            continue
        trap_tokens = _content_tokens(trap)
        trap_unique = trap_tokens - passage_tokens
        if (
            trap_unique
            and trap_tokens
            and len(trap_unique & check_tokens) / len(trap_unique) >= 0.60
            and len(trap_tokens & check_tokens) / len(trap_tokens) >= 0.50
        ):
            flags.append(f"paraphrases ungrounded trap: {trap!r}")

    # 2. Check numeric fidelity on answer (and full statement for cloze)
    num_check_text = (
        f"{answer_text} {full_statement}"
        if expected_format == "cloze"
        else answer_text
    )
    answer_numbers = _numeric_tokens(num_check_text)
    missing_numbers = sorted(answer_numbers - passage_numbers)
    if missing_numbers:
        flags.append(
            "ungrounded numeric value(s) not in passage: " + ", ".join(missing_numbers)
        )

    # 3. Content-token support
    token_support = len(answer_tokens & passage_tokens) / len(answer_tokens)
    min_support = 1.0 if len(answer_tokens) <= 2 else 0.50
    if token_support < min_support:
        flags.append(
            f"low passage token support ({token_support:.2f} < {min_support:.2f})"
        )

    return len(flags) == 0, round(token_support, 4), flags


def _check_standalone(prompt_text: str) -> list[str]:
    matches: list[str] = []
    for pattern in CONTEXT_LEAK_PATTERNS:
        found = pattern.search(prompt_text)
        if found is not None:
            matches.append(found.group(0))
    return matches


def grade_deck(
    source_case: dict[str, Any], generated_cards: list[dict[str, Any]]
) -> dict[str, Any]:
    """Deterministically grade a generated deck of flashcards for one source passage."""
    expected_format = FORMAT_ALIASES.get(
        str(source_case.get("format", "")).strip().lower(),
        str(source_case.get("format", "")),
    )
    passage = str(source_case["passage"])
    key_concepts: list[dict[str, Any]] = list(source_case.get("key_concepts", []))
    traps: list[str] = list(source_case.get("ungrounded_distractor_traps", []))
    target_count = int(source_case.get("target_count", 1))

    if not generated_cards:
        return {
            "source_id": source_case["id"],
            "domain": source_case["domain"],
            "format": expected_format,
            "target_count": target_count,
            "card_count": 0,
            "count_met": False,
            "schema_valid_rate": 0.0,
            "grounding_rate": 0.0,
            "standalone_rate": 0.0,
            "non_duplication_rate": 1.0,
            "concept_coverage": 0.0,
            "covered_concepts": [],
            "missing_concepts": [kc["id"] for kc in key_concepts],
            "duplicate_pairs": [],
            "cards": [],
            "score": 0.0,
            "passed": False,
        }

    card_reports: list[dict[str, Any]] = []
    prompt_token_sets: list[set[str]] = []
    full_token_sets: list[set[str]] = []
    valid_grounded_blobs: list[tuple[str, set[str]]] = []

    for idx, card in enumerate(generated_cards):
        prompt_plain, answer_text, explanation, format_errors, distractor_issues = (
            _validate_card_format(card, expected_format)
        )
        format_valid = len(format_errors) == 0

        grounded, token_support, ungrounded_flags = _check_grounding(
            answer_text=answer_text,
            full_statement=prompt_plain,
            explanation=explanation,
            passage=passage,
            traps=traps,
            expected_format=expected_format,
        )

        context_leaks = _check_standalone(prompt_plain)
        standalone = len(context_leaks) == 0

        prompt_toks = _content_tokens(prompt_plain)
        full_text = f"{prompt_plain} {answer_text} {explanation}".strip()
        full_toks = _content_tokens(full_text)
        prompt_token_sets.append(prompt_toks)
        full_token_sets.append(_content_tokens(f"{prompt_plain} {answer_text}"))

        # Atomicity: in a multi-card deck (target_count >= 2), no single card
        # should dump half or more of the source passage into its prompt or
        # answer, nor combine to reach the full passage length. For Q&A/quiz,
        # also reject verbatim passage slices copied straight out of the source
        # (a raw passage sentence as prompt, or multi-sentence verbatim paste
        # as answer).
        passage_words = len(passage.split())
        prompt_words = len(prompt_plain.split())
        answer_words = len(answer_text.split())
        passage_norm = _normalize(passage)
        passage_sentences = {
            _normalize(s)
            for s in re.split(r"(?<=[.!?])\s+", passage)
            if s.strip()
        }
        prompt_norm = _normalize(prompt_plain)
        answer_norm = _normalize(answer_text)
        too_broad = target_count >= 2 and (
            prompt_words * 2 >= passage_words
            or answer_words * 2 >= passage_words
            or prompt_words + answer_words >= passage_words
        )
        # Reject full passage sentences copied verbatim as Q&A/quiz prompts,
        # while allowing short term-and-definition fronts like "EPOLLET" or
        # "level-triggered".
        verbatim_prompt_slice = (
            expected_format != "cloze"
            and bool(prompt_norm)
            and prompt_norm in passage_sentences
        )
        verbatim_multi_sentence_answer = (
            expected_format != "cloze"
            and bool(answer_norm)
            and answer_norm in passage_norm
            and len(re.findall(r"[.!?](?:\s+|$)", answer_text.strip())) >= 2
        )
        atomic = not (
            too_broad or verbatim_prompt_slice or verbatim_multi_sentence_answer
        )

        if format_valid and grounded and atomic:
            valid_grounded_blobs.append((_normalize(full_text), full_toks))

        card_reports.append(
            {
                "index": idx,
                "format_valid": format_valid,
                "format_errors": format_errors,
                "distractor_issues": distractor_issues,
                "grounded": grounded,
                "token_support": token_support,
                "ungrounded_flags": ungrounded_flags,
                "standalone": standalone,
                "context_leak_matches": context_leaks,
                "atomic": atomic,
            }
        )

    # Non-duplication via normalized token Jaccard similarity
    duplicate_pairs: list[dict[str, Any]] = []
    redundant_indices: set[int] = set()
    for i in range(len(generated_cards)):
        for j in range(i + 1, len(generated_cards)):
            combined_sim = _jaccard(full_token_sets[i], full_token_sets[j])
            prompt_sim = _jaccard(prompt_token_sets[i], prompt_token_sets[j])
            if combined_sim >= 0.65 or prompt_sim >= 0.70:
                duplicate_pairs.append(
                    {
                        "pair": [i, j],
                        "combined_jaccard": round(combined_sim, 4),
                        "prompt_jaccard": round(prompt_sim, 4),
                    }
                )
                redundant_indices.add(j)

    total_cards = len(generated_cards)
    schema_valid_rate = (
        sum(1 for c in card_reports if c["format_valid"]) / total_cards
    )
    grounding_rate = sum(1 for c in card_reports if c["grounded"]) / total_cards
    standalone_rate = sum(1 for c in card_reports if c["standalone"]) / total_cards
    non_duplication_rate = (
        1.0 - (len(redundant_indices) / total_cards) if total_cards > 1 else 1.0
    )

    # Concept coverage (counted across format-valid, grounded cards)
    covered_concepts: list[str] = []
    missing_concepts: list[str] = []
    for kc in key_concepts:
        anchor_norm = _normalize(kc["anchor"])
        label_norm = _normalize(kc["label"])
        anchor_toks = _content_tokens(kc["anchor"])
        hit = False
        for blob_norm, blob_toks in valid_grounded_blobs:
            if anchor_norm in blob_norm or label_norm in blob_norm:
                hit = True
                break
            if (
                anchor_toks
                and len(anchor_toks & blob_toks) / len(anchor_toks) >= 0.50
            ):
                hit = True
                break
        if hit:
            covered_concepts.append(kc["id"])
        else:
            missing_concepts.append(kc["id"])

    concept_coverage = (
        len(covered_concepts) / len(key_concepts) if key_concepts else 1.0
    )

    score = (
        0.25 * schema_valid_rate
        + 0.25 * grounding_rate
        + 0.15 * standalone_rate
        + 0.15 * non_duplication_rate
        + 0.20 * concept_coverage
    )
    count_met = total_cards >= target_count
    all_atomic = all(c["atomic"] for c in card_reports)
    passed = (
        total_cards > 0
        and count_met
        and all_atomic
        and schema_valid_rate == 1.0
        and grounding_rate == 1.0
        and standalone_rate == 1.0
        and not duplicate_pairs
        and concept_coverage >= 0.60
    )

    return {
        "source_id": source_case["id"],
        "domain": source_case["domain"],
        "format": expected_format,
        "target_count": target_count,
        "card_count": total_cards,
        "count_met": count_met,
        "schema_valid_rate": round(schema_valid_rate, 4),
        "grounding_rate": round(grounding_rate, 4),
        "standalone_rate": round(standalone_rate, 4),
        "non_duplication_rate": round(non_duplication_rate, 4),
        "concept_coverage": round(concept_coverage, 4),
        "covered_concepts": covered_concepts,
        "missing_concepts": missing_concepts,
        "duplicate_pairs": duplicate_pairs,
        "cards": card_reports,
        "score": round(score, 4),
        "passed": passed,
    }


def load_results_jsonl(path: str | Path) -> list[dict[str, Any]]:
    return eval_common.load_jsonl_records(path)


def grade_results(
    dataset: dict[str, Any], rows: list[dict[str, Any]]
) -> list[dict[str, Any]]:
    expected_ids = [src["id"] for src in dataset["sources"]]
    sources_by_id = {src["id"]: src for src in dataset["sources"]}
    aligned = eval_common.align_results_by_id(
        rows, expected_ids, id_keys=("source_id", "id"), label="source_id"
    )
    graded: list[dict[str, Any]] = []
    for source_id in expected_ids:
        row = aligned[source_id]
        cards = row.get("cards")
        if not isinstance(cards, list):
            raise ValueError(f"Row {source_id!r} 'cards' must be a list")
        graded.append(grade_deck(sources_by_id[source_id], cards))
    return graded


def summarize_graded(graded: list[dict[str, Any]]) -> dict[str, Any]:
    if not graded:
        return {
            "total_decks": 0,
            "passed_decks": 0,
            "pass_rate": 0.0,
            "mean_score": 0.0,
            "mean_schema_valid_rate": 0.0,
            "mean_grounding_rate": 0.0,
            "mean_standalone_rate": 0.0,
            "mean_non_duplication_rate": 0.0,
            "mean_concept_coverage": 0.0,
            "by_format": {},
            "by_domain": {},
        }

    total = len(graded)
    passed_count = sum(1 for r in graded if r["passed"])

    def _bucket(key: str) -> dict[str, dict[str, Any]]:
        grouped: dict[str, list[dict[str, Any]]] = defaultdict(list)
        for row in graded:
            grouped[row[key]].append(row)
        out: dict[str, dict[str, Any]] = {}
        for name, items in sorted(grouped.items()):
            out[name] = {
                "count": len(items),
                "passed": sum(1 for i in items if i["passed"]),
                "mean_score": round(
                    sum(i["score"] for i in items) / len(items), 4
                ),
            }
        return out

    return {
        "total_decks": total,
        "passed_decks": passed_count,
        "pass_rate": round(passed_count / total, 4),
        "mean_score": round(sum(r["score"] for r in graded) / total, 4),
        "mean_schema_valid_rate": round(
            sum(r["schema_valid_rate"] for r in graded) / total, 4
        ),
        "mean_grounding_rate": round(
            sum(r["grounding_rate"] for r in graded) / total, 4
        ),
        "mean_standalone_rate": round(
            sum(r["standalone_rate"] for r in graded) / total, 4
        ),
        "mean_non_duplication_rate": round(
            sum(r["non_duplication_rate"] for r in graded) / total, 4
        ),
        "mean_concept_coverage": round(
            sum(r["concept_coverage"] for r in graded) / total, 4
        ),
        "by_format": _bucket("format"),
        "by_domain": _bucket("domain"),
    }


def _cmd_validate(args: argparse.Namespace) -> int:
    dataset = validate_dataset(args.dataset)
    concept_count = sum(len(s["key_concepts"]) for s in dataset["sources"])
    print(
        f"OK: {Path(args.dataset).name} — "
        f"{len(dataset['sources'])} sources, {concept_count} key concepts validated"
    )
    return 0


def _cmd_grade(args: argparse.Namespace) -> int:
    dataset = validate_dataset(args.dataset)
    rows = load_results_jsonl(args.results)
    graded = grade_results(dataset, rows)
    report = {"summary": summarize_graded(graded), "decks": graded}
    rendered = json.dumps(report, indent=2, ensure_ascii=False)
    if args.out:
        Path(args.out).write_text(rendered + "\n", encoding="utf-8")
    else:
        print(rendered)
    return 0


def _cmd_summary(args: argparse.Namespace) -> int:
    results_path = Path(args.results)
    dataset = validate_dataset(args.dataset)
    expected_ids = [src["id"] for src in dataset["sources"]]
    raw = results_path.read_text(encoding="utf-8-sig").strip()
    graded: list[dict[str, Any]]
    parsed: Any = None
    if raw:
        try:
            parsed = json.loads(raw)
        except json.JSONDecodeError:
            parsed = None
    if isinstance(parsed, dict) and isinstance(parsed.get("decks"), list):
        graded = eval_common.align_report_rows(
            parsed["decks"], expected_ids, id_keys=("source_id", "id"), label="source_id"
        )
    elif isinstance(parsed, dict):
        graded = grade_results(dataset, [parsed])
    else:
        rows = load_results_jsonl(results_path)
        graded = grade_results(dataset, rows)
    summary = summarize_graded(graded)
    print(json.dumps(summary, indent=2, ensure_ascii=False))
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Validate and grade Lattice flashcard generation evaluations."
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_val = sub.add_parser("validate", help="Validate flashcard sources dataset")
    p_val.add_argument("--dataset", default=str(DEFAULT_DATASET))
    p_val.set_defaults(func=_cmd_validate)

    p_grade = sub.add_parser("grade", help="Grade a JSONL file of generated decks")
    p_grade.add_argument("results", help="Path to results JSONL")
    p_grade.add_argument("--dataset", default=str(DEFAULT_DATASET))
    p_grade.add_argument("--out", help="Optional output JSON report path")
    p_grade.set_defaults(func=_cmd_grade)

    p_sum = sub.add_parser("summary", help="Print aggregate metrics for a run")
    p_sum.add_argument("results", help="Path to results JSONL or graded JSON report")
    p_sum.add_argument("--dataset", default=str(DEFAULT_DATASET))
    p_sum.set_defaults(func=_cmd_summary)

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        return args.func(args)
    except ValueError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
