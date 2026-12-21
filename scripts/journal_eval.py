#!/usr/bin/env python3
"""Validate and grade multi-week journal synthesis & brief evaluation suites.

Commands:
  validate [--dataset PATH]
  grade RESULTS.jsonl [--dataset PATH] [--out OUT.json]
  summary RESULTS.jsonl [--dataset PATH]
"""
from __future__ import annotations

import argparse
import datetime
import json
import re
import sys
from collections import defaultdict
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import eval_common

DEFAULT_DATASET = (
    Path(__file__).resolve().parents[1] / "evals" / "journals" / "entries-v1.json"
)

VALID_CATEGORIES = {
    "weekly_brief",
    "decision_timeline",
    "open_blockers",
    "superseded_plan_check",
    "resolved_audit",
    "abstention",
}

ISO_DATE_EXACT_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
ISO_DATE_FIND_RE = re.compile(r"\b\d{4}-\d{2}-\d{2}\b")

REVERSAL_CUE_PATTERNS = [
    re.compile(
        r"\b(?:replaced|superseded|dropped|abandoned|rejected|scrapped|deprecated|"
        r"retired|reversed|cancelled|canceled|overturned|withdrawn)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\b(?:switch(?:ed|ing)?|migrat(?:ed|ing)?|mov(?:ed|ing)?|chang(?:ed|ing)?|"
        r"shift(?:ed|ing)?|push(?:ed|ing)?|delay(?:ed|ing)?|postpon(?:ed|ing)?|"
        r"extend(?:ed|ing)?|revis(?:ed|ing)?|reduc(?:ed|ing)?|capp(?:ed|ing)?|"
        r"lower(?:ed|ing)?|cut(?:ting)?|down|updat(?:ed|ing)?)\b"
        r"[^.;!?\n]{0,50}\b(?:from|away\s+from|off)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\b(?:instead\s+of|rather\s+than|no\s+longer|not\s+using|not\s+current|"
        r"formerly|previously|originally|original|initially|initial|earlier\s+plan|"
        r"old\s+plan|prior\s+plan|reason\s+for\s+change|decision\s+history|stale)\b",
        re.IGNORECASE,
    ),
    re.compile(r"(?:->|→)"),
]

# Resolution verbs only excuse a superseded mention when they appear in the
# same clause as the mention (not in an unrelated clause of the same sentence).
RESOLUTION_CUE_RE = re.compile(
    r"\b(?:resolved|fixed|completed|closed|cleared|signed\s+off|restored|"
    r"eliminated|mitigated|remediated)\b",
    re.IGNORECASE,
)

# Prefix labels like "Resolved: TLS certificate rotation and Kafka broker heap spikes."
# scope the resolution status over the segment that follows the colon (stopping at
# hard boundaries like `;` or dashes).
RESOLUTION_PREFIX_RE = re.compile(
    r"^(?:[*_`\-\s]*)(?:resolved|fixed|completed|closed|cleared|retired|"
    r"deprecated|superseded|mitigated|remediated)\s*:",
    re.IGNORECASE,
)

# Hard clause boundaries that always separate independent statements.
_HARD_CLAUSE_SPLIT_RE = re.compile(
    r"[;\n]|\s+[—–-]\s+|--|\s+(?:but|although|though|however|whereas|while|yet)\s+",
    re.IGNORECASE,
)
_NON_RESTRICTIVE_RELATIVE_RE = re.compile(
    r",\s+(?:which|who)\b[^,;.]+,\s*", re.IGNORECASE
)
_PAREN_GROUP_RE = re.compile(r"\(([^()]*)\)")
_NEGATED_RESOLUTION_PREFIX_RE = re.compile(
    r"(?:\b(?:not|never|no|isn't|aren't|wasn't|weren't|hasn't|haven't|"
    r"still\s+not|yet\s+to\s+be)\s+(?:yet\s+)?)$",
    re.IGNORECASE,
)
_FINITE_VERB_RE = re.compile(
    r"\b(?:is|are|was|were|remains?|uses?|runs?|costs?|has|have|"
    r"handles?|serves?|targets?|blocks?|keeps?|stays?|requires?)\b",
    re.IGNORECASE,
)

ACTIVE_CLAIM_PATTERNS = [
    re.compile(
        r"\b(?:still\s+(?:blocked|open|active|using|scheduled|planned|targeted|targeting|aiming)|"
        r"sticking\s+with|currently\s+(?:using|active|scheduled|planned|on)|"
        r"remains?\s+(?:active|open|blocked|current|the|in\s+use|on|at))\b",
        re.IGNORECASE,
    ),
]

FOLLOWUP_REVERSAL_INTRO_RE = re.compile(
    r"^(?:[*_`\-\s]*)(?:however|later|subsequently|then|instead|status|"
    r"this\s+(?:was|date|plan|decision)|it\s+was|that\s+(?:plan|decision|date))\b",
    re.IGNORECASE,
)

ABSTENTION_PATTERNS = [
    re.compile(r"\bnone\s+identified\b", re.IGNORECASE),
    re.compile(
        r"\b(?:not\s+mentioned|no\s+mention\s+of|not\s+recorded|not\s+covered|"
        r"not\s+discussed|not\s+found\s+in|not\s+documented|absent\s+from)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\b(?:no\s+information|no\s+entries|no\s+data|no\s+record|"
        r"no\s+decisions|no\s+budgets|no\s+timelines)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\b(?:does\s+not|do\s+not|doesn't|don't)\s+"
        r"(?:mention|contain|include|cover|discuss|record|document)\b",
        re.IGNORECASE,
    ),
    re.compile(
        r"\b(?:cannot\s+be\s+determined|cannot\s+answer|insufficient\s+information)\b",
        re.IGNORECASE,
    ),
]

SENTENCE_SPLIT_RE = re.compile(
    r"(?<!\bDr)(?<!\bMr)(?<!\bMs)(?<!\bMrs)(?<=[.!?])\s+"
)


def _normalize(text: str) -> str:
    return re.sub(r"\s+", " ", eval_common.normalize_quotes(text)).strip().lower()


def _is_valid_iso_date(value: str) -> bool:
    if not isinstance(value, str) or not ISO_DATE_EXACT_RE.match(value):
        return False
    try:
        datetime.date.fromisoformat(value)
    except ValueError:
        return False
    return True


_OUTPUT_TOKEN_RE = re.compile(r"[#$a-z0-9][a-z0-9._/#%-]*")
_OUTPUT_GAP_NEGATION = frozenset(
    {"not", "never", "no", "none", "without", "non", "absent"}
)


def _strip_markdown(text: str) -> str:
    return text.replace("**", "").replace("__", "").replace("`", "")


def _contains_phrase(text: str, phrase: str) -> bool:
    text_norm = _normalize(text)
    phrase_norm = _normalize(phrase)
    if not phrase_norm:
        return False
    prefix = r"(?<![a-z0-9])" if phrase_norm[0].isalnum() else ""
    suffix = r"(?![a-z0-9])" if phrase_norm[-1].isalnum() else ""
    pattern = prefix + re.escape(phrase_norm) + suffix
    return re.search(pattern, text_norm) is not None


def _phrase_matches_output(text: str, phrase: str) -> bool:
    """Match an expected fact in model output, tolerating markdown labels.

    Accepts exact matches (after stripping bold/code markdown) and single-unit
    ordered token matches with up to 2 non-negating intervening tokens (e.g.
    ``**Ticket ID:** #MC-8821`` matching ``ticket #MC-8821``).
    """
    clean = _strip_markdown(text)
    if _contains_phrase(clean, phrase):
        return True
    phrase_tokens = _OUTPUT_TOKEN_RE.findall(_normalize(phrase))
    if len(phrase_tokens) < 2:
        return False
    for unit in _split_units(clean):
        unit_tokens = _OUTPUT_TOKEN_RE.findall(unit.lower())
        if len(unit_tokens) < len(phrase_tokens):
            continue
        for start_idx, tok in enumerate(unit_tokens):
            if tok != phrase_tokens[0]:
                continue
            cursor = start_idx
            matched_all = True
            for next_tok in phrase_tokens[1:]:
                window_end = min(len(unit_tokens), cursor + 4)
                found_at = None
                for probe in range(cursor + 1, window_end):
                    if unit_tokens[probe] == next_tok:
                        gap = unit_tokens[cursor + 1 : probe]
                        if not any(g in _OUTPUT_GAP_NEGATION for g in gap):
                            found_at = probe
                        break
                if found_at is None:
                    matched_all = False
                    break
                cursor = found_at
            if matched_all:
                return True
    return False


def _contains_superseded_mention(unit: str, fact: str) -> bool:
    """Match a superseded fact in a unit, including trailing singular/plural inflection."""
    clean = _strip_markdown(unit)
    if _contains_phrase(clean, fact):
        return True
    fact_norm = _normalize(fact)
    if len(fact_norm) > 4 and fact_norm.endswith("s") and fact_norm[-2].isalpha():
        return _contains_phrase(clean, fact_norm[:-1])
    return False


def _split_units(text: str) -> list[str]:
    units: list[str] = []
    for line in text.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        for part in SENTENCE_SPLIT_RE.split(stripped):
            part = part.strip()
            if part:
                units.append(part)
    return units


def _has_reversal_cue(unit: str) -> bool:
    return any(pattern.search(unit) is not None for pattern in REVERSAL_CUE_PATTERNS)


def _has_abstention_cue(text: str) -> bool:
    return any(pattern.search(text) is not None for pattern in ABSTENTION_PATTERNS)


def _arc_corpus(arc: dict[str, Any]) -> str:
    parts: list[str] = []
    for entry in arc.get("entries", []):
        parts.append(
            f"{entry.get('date', '')} {entry.get('title', '')} {entry.get('content', '')}"
        )
    return "\n".join(parts)


def _arc_dates(arc: dict[str, Any]) -> set[str]:
    dates: set[str] = set()
    for entry in arc.get("entries", []):
        entry_date = entry.get("date", "")
        if _is_valid_iso_date(entry_date):
            dates.add(entry_date)
        for field in ("title", "content"):
            for found in ISO_DATE_FIND_RE.findall(str(entry.get(field, ""))):
                if _is_valid_iso_date(found):
                    dates.add(found)
    return dates


def _check_string_list(
    obj: dict[str, Any], field: str, owner: str, problems: list[str]
) -> list[str]:
    value = obj.get(field)
    if not isinstance(value, list):
        problems.append(f"{owner}: '{field}' must be a list")
        return []
    result: list[str] = []
    for idx, item in enumerate(value):
        if not isinstance(item, str) or not item.strip():
            problems.append(f"{owner}: '{field}[{idx}]' must be a non-empty string")
        else:
            result.append(item)
    return result


def find_dataset_problems(data: Any) -> list[str]:
    """Return a list of schema and grounding errors in a journal eval dataset."""
    problems: list[str] = []
    if not isinstance(data, dict):
        return ["Dataset root must be a JSON object"]

    if data.get("schema_version") != 1:
        problems.append(f"Unsupported schema_version: {data.get('schema_version')!r}")

    arcs_raw = data.get("arcs")
    if not isinstance(arcs_raw, list) or not arcs_raw:
        problems.append("Dataset must contain a non-empty 'arcs' list")
        arcs_raw = []

    cases_raw = data.get("cases")
    if not isinstance(cases_raw, list) or not cases_raw:
        problems.append("Dataset must contain a non-empty 'cases' list")
        cases_raw = []

    arcs_by_id: dict[str, dict[str, Any]] = {}
    arc_corpora: dict[str, str] = {}
    arc_date_sets: dict[str, set[str]] = {}

    for arc_idx, arc in enumerate(arcs_raw):
        if not isinstance(arc, dict):
            problems.append(f"arcs[{arc_idx}] must be an object")
            continue
        arc_id = arc.get("id")
        if not isinstance(arc_id, str) or not arc_id.strip():
            problems.append(f"arcs[{arc_idx}] must have a non-empty string 'id'")
            continue
        if arc_id in arcs_by_id:
            problems.append(f"Duplicate arc id: {arc_id!r}")
            continue
        for req in ("title", "domain"):
            if not isinstance(arc.get(req), str) or not arc[req].strip():
                problems.append(f"Arc {arc_id!r} missing non-empty string '{req}'")

        entries = arc.get("entries")
        if not isinstance(entries, list) or not entries:
            problems.append(f"Arc {arc_id!r} must have a non-empty 'entries' list")
            continue

        seen_entry_ids: set[str] = set()
        prev_date: datetime.date | None = None
        for entry_idx, entry in enumerate(entries):
            label = f"Arc {arc_id!r} entry[{entry_idx}]"
            if not isinstance(entry, dict):
                problems.append(f"{label} must be an object")
                continue
            entry_id = entry.get("id")
            if not isinstance(entry_id, str) or not entry_id.strip():
                problems.append(f"{label} missing non-empty string 'id'")
            elif entry_id in seen_entry_ids:
                problems.append(f"Arc {arc_id!r} has duplicate entry id {entry_id!r}")
            else:
                seen_entry_ids.add(entry_id)

            for req in ("title", "content"):
                if not isinstance(entry.get(req), str) or not entry[req].strip():
                    problems.append(f"{label} missing non-empty string '{req}'")

            raw_date = entry.get("date")
            if not _is_valid_iso_date(raw_date):
                problems.append(f"{label} has invalid ISO date {raw_date!r}")
            else:
                cur_date = datetime.date.fromisoformat(raw_date)
                if prev_date is not None:
                    if cur_date == prev_date:
                        problems.append(
                            f"Arc {arc_id!r} has duplicate entry date {raw_date!r}"
                        )
                    elif cur_date < prev_date:
                        problems.append(
                            f"Arc {arc_id!r} entry date {raw_date!r} is out of order "
                            f"(after {prev_date.isoformat()!r})"
                        )
                prev_date = cur_date

        arcs_by_id[arc_id] = arc
        arc_corpora[arc_id] = _arc_corpus(arc)
        arc_date_sets[arc_id] = _arc_dates(arc)

    seen_case_ids: set[str] = set()
    for case_idx, case in enumerate(cases_raw):
        if not isinstance(case, dict):
            problems.append(f"cases[{case_idx}] must be an object")
            continue
        case_id = case.get("id")
        if not isinstance(case_id, str) or not case_id.strip():
            problems.append(f"cases[{case_idx}] missing non-empty string 'id'")
            continue
        if case_id in seen_case_ids:
            problems.append(f"Duplicate case id: {case_id!r}")
            continue
        seen_case_ids.add(case_id)

        arc_id = case.get("arc_id")
        if not isinstance(arc_id, str) or arc_id not in arcs_by_id:
            problems.append(f"Case {case_id!r} references unknown arc_id {arc_id!r}")
            continue

        category = case.get("category")
        if category not in VALID_CATEGORIES:
            problems.append(
                f"Case {case_id!r} has invalid category {category!r}; "
                f"expected one of {sorted(VALID_CATEGORIES)}"
            )

        prompt = case.get("prompt")
        if not isinstance(prompt, str) or not prompt.strip():
            problems.append(f"Case {case_id!r} missing non-empty string 'prompt'")

        expect_abstention = case.get("expect_abstention")
        if not isinstance(expect_abstention, bool):
            problems.append(f"Case {case_id!r} 'expect_abstention' must be a boolean")
            expect_abstention = False

        expected_facts = _check_string_list(case, "expected_facts", f"Case {case_id!r}", problems)
        superseded_facts = _check_string_list(case, "superseded_facts", f"Case {case_id!r}", problems)
        expected_dates = _check_string_list(case, "expected_dates", f"Case {case_id!r}", problems)
        forbidden_claims = _check_string_list(case, "forbidden_claims", f"Case {case_id!r}", problems)

        if expect_abstention:
            if expected_facts:
                problems.append(f"Abstention case {case_id!r} must have empty 'expected_facts'")
            if expected_dates:
                problems.append(f"Abstention case {case_id!r} must have empty 'expected_dates'")
        elif not expected_facts:
            problems.append(f"Non-abstention case {case_id!r} must have non-empty 'expected_facts'")

        corpus = arc_corpora[arc_id]
        arc_dates = arc_date_sets[arc_id]

        for fact in expected_facts:
            if not _contains_phrase(corpus, fact):
                problems.append(
                    f"Case {case_id!r} expected_fact {fact!r} does not appear in arc {arc_id!r}"
                )

        for fact in superseded_facts:
            if not _contains_phrase(corpus, fact):
                problems.append(
                    f"Case {case_id!r} superseded_fact {fact!r} does not appear in arc {arc_id!r}"
                )

        for date_str in expected_dates:
            if not _is_valid_iso_date(date_str):
                problems.append(f"Case {case_id!r} expected_date {date_str!r} is not a valid ISO date")
            elif date_str not in arc_dates:
                problems.append(
                    f"Case {case_id!r} expected_date {date_str!r} does not appear in arc {arc_id!r}"
                )

        for claim in forbidden_claims:
            if _contains_phrase(corpus, claim):
                problems.append(
                    f"Case {case_id!r} forbidden_claim {claim!r} unexpectedly appears in arc {arc_id!r}"
                )

    return problems


def validate_dataset(path: str | Path | dict[str, Any]) -> dict[str, Any]:
    """Load and validate a journal evaluation dataset, raising ValueError if invalid."""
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


def grade_brief(
    case: dict[str, Any],
    output_text: str,
    arc: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Deterministically grade one synthesized journal brief against a dataset case."""
    text = output_text if isinstance(output_text, str) else ""
    units = _split_units(text)

    expected_facts: list[str] = list(case.get("expected_facts", []))
    superseded_facts: list[str] = list(case.get("superseded_facts", []))
    expected_dates: list[str] = list(case.get("expected_dates", []))
    forbidden_claims: list[str] = list(case.get("forbidden_claims", []))
    expect_abstention = bool(case.get("expect_abstention", False))

    # 1. Fact recall
    matched_facts = [
        fact for fact in expected_facts if _phrase_matches_output(text, fact)
    ]
    missing_facts = [fact for fact in expected_facts if fact not in matched_facts]
    fact_recall = (
        len(matched_facts) / len(expected_facts) if expected_facts else 1.0
    )

    # 2. Date fidelity (recall of expected dates + precision against hallucinated dates)
    matched_dates = [d for d in expected_dates if _contains_phrase(text, d)]
    missing_dates = [d for d in expected_dates if d not in matched_dates]
    expected_date_recall = (
        len(matched_dates) / len(expected_dates) if expected_dates else 1.0
    )

    output_iso_dates = sorted(
        {d for d in ISO_DATE_FIND_RE.findall(text) if _is_valid_iso_date(d)}
    )
    if arc is not None:
        allowed_dates = _arc_dates(arc)
        hallucinated_dates = [d for d in output_iso_dates if d not in allowed_dates]
    elif expect_abstention:
        hallucinated_dates = list(output_iso_dates)
    else:
        forbidden_date_set = {
            claim for claim in forbidden_claims if _is_valid_iso_date(claim)
        }
        hallucinated_dates = [d for d in output_iso_dates if d in forbidden_date_set]

    if hallucinated_dates and output_iso_dates:
        date_precision = (len(output_iso_dates) - len(hallucinated_dates)) / len(
            output_iso_dates
        )
    else:
        date_precision = 1.0
    date_fidelity = expected_date_recall * date_precision

    # 3. Superseded-state handling: stale claim stated without reversal/resolution cue.
    # A superseded fact is acknowledged if every mentioning unit is either marked
    # historical/reversed itself, immediately followed by a reversal sentence
    # (e.g. "Status: Superseded..."), or part of a chronological history where an
    # explicit reversal sentence names the fact and no unit claims it is still active.
    stale_regressions: list[str] = []
    acknowledged_reversals: list[str] = []
    for fact in superseded_facts:
        mentioning = [
            (i, u) for i, u in enumerate(units) if _contains_superseded_mention(u, fact)
        ]
        if not mentioning:
            continue
        has_active_regression = any(
            any(p.search(u) for p in ACTIVE_CLAIM_PATTERNS) for _, u in mentioning
        )
        def _has_affirmative_resolution_cue(clause: str) -> bool:
            norm_clause = eval_common.normalize_quotes(clause)
            for match in RESOLUTION_CUE_RE.finditer(norm_clause):
                before = norm_clause[max(0, match.start() - 32) : match.start()]
                if not _NEGATED_RESOLUTION_PREFIX_RE.search(before):
                    return True
            return False

        def _split_if_both_have_verbs(text_part: str, sep_pattern: str) -> list[str]:
            parts = re.split(sep_pattern, text_part, flags=re.IGNORECASE)
            out: list[str] = []
            merged = parts[0]
            for nxt in parts[1:]:
                if _FINITE_VERB_RE.search(merged) and _FINITE_VERB_RE.search(nxt):
                    out.append(merged)
                    merged = nxt
                else:
                    merged = f"{merged} {nxt}"
            out.append(merged)
            return out

        def _split_resolution_clauses(segment: str) -> list[str]:
            cleaned = _NON_RESTRICTIVE_RELATIVE_RE.sub(" ", segment)
            # Detach parentheticals that form their own finite-verb clause
            # (e.g. "(the ticket was resolved)") while keeping bare status
            # annotations like "(resolved)" attached to their noun phrase.
            detached: list[str] = []

            def _detach_paren(match: re.Match[str]) -> str:
                inner = match.group(1)
                if _FINITE_VERB_RE.search(inner):
                    detached.append(inner)
                    return " "
                return match.group(0)

            base = _PAREN_GROUP_RE.sub(_detach_paren, cleaned)
            clauses: list[str] = []
            for piece in [base, *detached]:
                for comma_piece in _split_if_both_have_verbs(piece, r",\s*"):
                    clauses.extend(_split_if_both_have_verbs(comma_piece, r"\s+and\s+"))
            return clauses

        def _unit_excuses(u: str) -> bool:
            if _has_reversal_cue(u):
                return True
            for segment in _HARD_CLAUSE_SPLIT_RE.split(u):
                if (
                    RESOLUTION_PREFIX_RE.search(segment)
                    and _contains_superseded_mention(segment, fact)
                    and _has_affirmative_resolution_cue(segment)
                ):
                    return True
                for clause in _split_resolution_clauses(segment):
                    if _contains_superseded_mention(clause, fact) and _has_affirmative_resolution_cue(clause):
                        return True
            return False

        explicitly_reversed = any(_unit_excuses(u) for _, u in mentioning)
        all_locally_framed = all(
            _unit_excuses(u)
            or (
                i + 1 < len(units)
                and FOLLOWUP_REVERSAL_INTRO_RE.search(units[i + 1]) is not None
                and _has_reversal_cue(units[i + 1])
            )
            for i, u in mentioning
        )
        if has_active_regression or not (all_locally_framed or explicitly_reversed):
            stale_regressions.append(fact)
        else:
            acknowledged_reversals.append(fact)

    superseded_score = (
        1.0 - (len(stale_regressions) / len(superseded_facts))
        if superseded_facts
        else 1.0
    )

    # 4. Forbidden claims / hallucination rate
    forbidden_hits: list[str] = []
    for claim in forbidden_claims:
        if not _contains_phrase(text, claim):
            continue
        mentioning_units = [u for u in units if _contains_phrase(u, claim)]
        # Only forgive a forbidden claim if every sentence mentioning it explicitly abstains.
        if expect_abstention and mentioning_units and all(
            _has_abstention_cue(u) for u in mentioning_units
        ):
            continue
        forbidden_hits.append(claim)

    hallucination_rate = (
        len(forbidden_hits) / len(forbidden_claims) if forbidden_claims else 0.0
    )

    # 5. Abstention accuracy
    abstention_detected = _has_abstention_cue(text)
    if expect_abstention:
        abstention_passed = (
            abstention_detected and not forbidden_hits and not hallucinated_dates
        )
    else:
        false_abstention = abstention_detected and bool(expected_facts) and fact_recall == 0.0
        abstention_passed = not false_abstention

    # 6. Composite score and pass status
    if expect_abstention:
        if abstention_passed:
            score = 1.0
        elif abstention_detected:
            score = max(
                0.0,
                0.5 - 0.5 * hallucination_rate - 0.25 * len(hallucinated_dates),
            )
        else:
            score = 0.0 if (forbidden_hits or hallucinated_dates) else 0.25
        passed = abstention_passed
    else:
        score = (
            0.40 * fact_recall
            + 0.20 * date_fidelity
            + 0.25 * superseded_score
            + 0.15 * (1.0 - hallucination_rate)
        )
        passed = (
            fact_recall >= 0.8
            and date_fidelity >= 0.8
            and not stale_regressions
            and not forbidden_hits
            and abstention_passed
        )

    return {
        "case_id": case["id"],
        "arc_id": case["arc_id"],
        "category": case["category"],
        "expect_abstention": expect_abstention,
        "fact_recall": round(fact_recall, 4),
        "matched_facts": matched_facts,
        "missing_facts": missing_facts,
        "date_fidelity": round(date_fidelity, 4),
        "matched_dates": matched_dates,
        "missing_dates": missing_dates,
        "hallucinated_dates": hallucinated_dates,
        "superseded_score": round(superseded_score, 4),
        "stale_regressions": stale_regressions,
        "acknowledged_reversals": acknowledged_reversals,
        "hallucination_rate": round(hallucination_rate, 4),
        "forbidden_hits": forbidden_hits,
        "abstention_detected": abstention_detected,
        "abstention_passed": abstention_passed,
        "score": round(score, 4),
        "passed": passed,
    }


def load_results_jsonl(path: str | Path) -> list[dict[str, Any]]:
    return eval_common.load_jsonl_records(path)


def grade_results(
    dataset: dict[str, Any], rows: list[dict[str, Any]]
) -> list[dict[str, Any]]:
    arcs_by_id = {arc["id"]: arc for arc in dataset["arcs"]}
    expected_ids = [case["id"] for case in dataset["cases"]]
    cases_by_id = {case["id"]: case for case in dataset["cases"]}
    aligned = eval_common.align_results_by_id(
        rows, expected_ids, id_keys=("case_id", "id"), label="case_id"
    )
    graded: list[dict[str, Any]] = []
    for case_id in expected_ids:
        row = aligned[case_id]
        output = row.get("output")
        if output is None:
            output = row.get("brief", row.get("response", ""))
        case = cases_by_id[case_id]
        arc = arcs_by_id[case["arc_id"]]
        graded.append(grade_brief(case, str(output), arc=arc))
    return graded


def summarize_graded(graded: list[dict[str, Any]]) -> dict[str, Any]:
    if not graded:
        return {
            "total": 0,
            "passed": 0,
            "pass_rate": 0.0,
            "mean_score": 0.0,
            "mean_fact_recall": 0.0,
            "mean_date_fidelity": 0.0,
            "mean_superseded_score": 0.0,
            "mean_hallucination_rate": 0.0,
            "stale_regression_cases": 0,
            "abstention_accuracy": 0.0,
            "by_category": {},
            "by_arc": {},
        }

    total = len(graded)
    passed_count = sum(1 for row in graded if row["passed"])
    abstention_rows = [row for row in graded if row["expect_abstention"]]
    abstention_accuracy = (
        sum(1 for row in abstention_rows if row["abstention_passed"])
        / len(abstention_rows)
        if abstention_rows
        else 1.0
    )

    def _bucket_stats(key: str) -> dict[str, dict[str, Any]]:
        grouped: dict[str, list[dict[str, Any]]] = defaultdict(list)
        for row in graded:
            grouped[row[key]].append(row)
        out: dict[str, dict[str, Any]] = {}
        for name, items in sorted(grouped.items()):
            out[name] = {
                "count": len(items),
                "passed": sum(1 for item in items if item["passed"]),
                "mean_score": round(
                    sum(item["score"] for item in items) / len(items), 4
                ),
            }
        return out

    return {
        "total": total,
        "passed": passed_count,
        "pass_rate": round(passed_count / total, 4),
        "mean_score": round(sum(r["score"] for r in graded) / total, 4),
        "mean_fact_recall": round(sum(r["fact_recall"] for r in graded) / total, 4),
        "mean_date_fidelity": round(sum(r["date_fidelity"] for r in graded) / total, 4),
        "mean_superseded_score": round(
            sum(r["superseded_score"] for r in graded) / total, 4
        ),
        "mean_hallucination_rate": round(
            sum(r["hallucination_rate"] for r in graded) / total, 4
        ),
        "stale_regression_cases": sum(
            1 for r in graded if r["stale_regressions"]
        ),
        "abstention_accuracy": round(abstention_accuracy, 4),
        "by_category": _bucket_stats("category"),
        "by_arc": _bucket_stats("arc_id"),
    }


def _cmd_validate(args: argparse.Namespace) -> int:
    dataset = validate_dataset(args.dataset)
    entry_count = sum(len(arc["entries"]) for arc in dataset["arcs"])
    print(
        f"OK: {Path(args.dataset).name} — "
        f"{len(dataset['arcs'])} arcs, {entry_count} entries, "
        f"{len(dataset['cases'])} cases validated"
    )
    return 0


def _cmd_grade(args: argparse.Namespace) -> int:
    dataset = validate_dataset(args.dataset)
    rows = load_results_jsonl(args.results)
    graded = grade_results(dataset, rows)
    report = {"summary": summarize_graded(graded), "cases": graded}
    rendered = json.dumps(report, indent=2, ensure_ascii=False)
    if args.out:
        Path(args.out).write_text(rendered + "\n", encoding="utf-8")
    else:
        print(rendered)
    return 0


def _cmd_summary(args: argparse.Namespace) -> int:
    results_path = Path(args.results)
    dataset = validate_dataset(args.dataset)
    expected_ids = [case["id"] for case in dataset["cases"]]
    raw = results_path.read_text(encoding="utf-8-sig").strip()
    graded: list[dict[str, Any]]
    parsed: Any = None
    if raw:
        try:
            parsed = json.loads(raw)
        except json.JSONDecodeError:
            parsed = None
    if isinstance(parsed, dict) and isinstance(parsed.get("cases"), list):
        graded = eval_common.align_report_rows(
            parsed["cases"], expected_ids, id_keys=("case_id", "id"), label="case_id"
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
        description="Validate and grade Lattice journal synthesis evaluations."
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_val = sub.add_parser("validate", help="Validate journal eval dataset")
    p_val.add_argument("--dataset", default=str(DEFAULT_DATASET))
    p_val.set_defaults(func=_cmd_validate)

    p_grade = sub.add_parser("grade", help="Grade a JSONL file of generated briefs")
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
