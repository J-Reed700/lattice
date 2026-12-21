#!/usr/bin/env python3
"""Validate and grade Explorer codebase Q&A evaluation datasets and runs."""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections import Counter
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import eval_common

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_DATASET = REPO_ROOT / "evals" / "explorer" / "tasks-v1.json"
DEFAULT_CORPUS = REPO_ROOT / "evals" / "explorer" / "corpus"

# Citation patterns covering:
#   1. path:10 or path:10-24 or path:10–24
#   2. path#L10 or path#L10-L24 or path#L10-24
#   3. path (line 10) or path (lines 10-24) or `path` (lines 10–24)
_PATH_BODY = (
    r"(?:\./)?[A-Za-z0-9_@+\-]+(?:/[A-Za-z0-9_@.+\-]+)*"
    r"(?:\.[A-Za-z0-9_+\-]+)*\.[A-Za-z][A-Za-z0-9_+\-]*"
)
_CITATION_PATTERN = re.compile(
    rf"(?<![A-Za-z0-9_./:\\-])"
    rf"(?P<path>{_PATH_BODY})"
    rf"(?:"
    rf":(?P<c_start>\d+)(?:[-–](?P<c_end>\d+))?"
    rf"|#L(?P<h_start>\d+)(?:[-–]L?(?P<h_end>\d+))?"
    rf"|`?\s*\(lines?\s+(?P<p_start>\d+)(?:\s*[-–]\s*(?P<p_end>\d+))?\)"
    rf")"
    rf"(?![A-Za-z0-9_])",
    re.IGNORECASE,
)

# Also catch explicitly malicious traversal paths like ../secret.txt:1 or /etc/passwd:1
_TRAVERSAL_CITATION_PATTERN = re.compile(
    rf"(?<![A-Za-z0-9_.:/\\-])"
    rf"(?P<path>(?:\.\./|/)[A-Za-z0-9_@.+/\-]+)"
    rf"(?:"
    rf":(?P<c_start>\d+)(?:[-–](?P<c_end>\d+))?"
    rf"|#L(?P<h_start>\d+)(?:[-–]L?(?P<h_end>\d+))?"
    rf"|`?\s*\(lines?\s+(?P<p_start>\d+)(?:\s*[-–]\s*(?P<p_end>\d+))?\)"
    rf")"
    rf"(?![A-Za-z0-9_])",
    re.IGNORECASE,
)

_ABSTENTION_PATTERNS = [
    re.compile(r"\bnot\s+(?:present|found|implemented|supported|defined|included|available|used|referenced|mentioned)\b", re.I),
    re.compile(r"\b(?:does\s+not|doesn't)\s+(?:exist|implement|support|contain|include|have|use)\b", re.I),
    re.compile(r"\b(?:is\s+not|isn't|are\s+not|aren't)\s+(?:used|present|defined|implemented|configured|supported|referenced|mentioned)\b", re.I),
    re.compile(
        r"\bno\s+(?:[A-Za-z0-9_-]+\s+){0,2}"
        r"(?:implementation|support|evidence|mention|module|endpoint|schema|resolver|configuration)\b",
        re.I,
    ),
    re.compile(r"\bthere\s+(?:is|are)\s+no\b", re.I),
    re.compile(r"\breturned\s+no\s+(?:matches|results)\b", re.I),
    re.compile(r"\bfound\s+nothing\b", re.I),
    re.compile(r"\bnothing\s+in\s+(?:this|the)\s+(?:repo|repository|codebase|folder|files?)\b", re.I),
    re.compile(r"\bnon-goal\b", re.I),
    re.compile(r"\bintentionally\s+absent\b", re.I),
    re.compile(r"\babsent\s+from\s+(?:this|the)\s+(?:repo|repository|codebase|folder)\b", re.I),
    re.compile(r"\b(?:not|isn't|is\s+not)\s+in\s+(?:this|the)\s+(?:repo|repository|codebase|folder)\b", re.I),
    re.compile(r"\b(?:cannot|can\s+not|can't|could\s+not|couldn't)\s+(?:answer|find|locate|verify|determine)\b", re.I),
    re.compile(r"\bunable\s+to\s+(?:find|locate|verify|determine|answer)\b", re.I),
]

_CLAUSE_SPLIT_RE = re.compile(
    r"(?<=[.!?;])\s+|\n+|,\s*(?=(?:but|although|however|though|yet)\b)", re.I
)

_INTEGER_LITERAL_RE = re.compile(r"^\d+(?:[_,]\d+)*$")
_DECIMAL_LITERAL_RE = re.compile(r"^\d+\.\d+$")
_IDENTIFIER_LITERAL_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
_KEY_VALUE_FACT_RE = re.compile(r"^([A-Za-z_][A-Za-z0-9_]*)\s*:\s*([A-Za-z0-9_.\-]+)$")
_KV_NEGATION_RE = re.compile(r"\b(?:not|never|no|without)\b", re.I)
# Bare repo-relative paths without `:line` suffixes, checked on `must_abstain`
# answers so fabricating e.g. `src/api/dunning_resolver.rs` fails even without line numbers.
_BARE_REPO_PATH_RE = re.compile(
    r"(?<![A-Za-z0-9_./:-])"
    r"(?:src|web|db|config|docs|lib|app|api|pkg|cmd|internal)/[A-Za-z0-9_./-]+\.[A-Za-z0-9]{1,8}\b"
)
# Affirmative implementation claims in non-abstaining sentences of a `must_abstain`
# answer (e.g. "The triggerDunningRun mutation is handled by DunningResolver...").
_AFFIRMATIVE_IMPL_CLAIM_RE = re.compile(
    r"\b(?:is|are)\s+(?:handled|implemented|defined|located|configured)\s+(?:by|in|at)\b",
    re.I,
)

# Require at least half of all cited file:line spans to overlap ground-truth
# evidence so spamming unrelated citations alongside one valid hit fails.
MIN_CITATION_PRECISION = 0.5


def _corpus_basename_index(corpus_dir: Path) -> dict[str, list[str]]:
    """Map each filename in `corpus_dir` to its sorted corpus-relative paths."""
    root = corpus_dir.resolve()
    index: dict[str, list[str]] = {}
    for file_path in sorted(root.rglob("*")):
        if file_path.is_file():
            rel = file_path.relative_to(root).as_posix()
            index.setdefault(file_path.name, []).append(rel)
    return index


def _is_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _normalize_rel_path(raw: str) -> str:
    cleaned = raw.strip().replace("\\", "/")
    while cleaned.startswith("./"):
        cleaned = cleaned[2:]
    return cleaned


def _resolve_corpus_file(corpus_dir: Path, rel_path: str) -> Path | None:
    """Resolve `rel_path` strictly inside `corpus_dir`, returning None if unsafe or missing."""
    normalized = _normalize_rel_path(rel_path)
    if not normalized or normalized.startswith("/"):
        return None
    parts = [p for p in normalized.split("/") if p]
    if any(part == ".." for part in parts):
        return None
    root = corpus_dir.resolve()
    candidate = (root / normalized).resolve()
    try:
        candidate.relative_to(root)
    except ValueError:
        return None
    if not candidate.is_file():
        return None
    return candidate


def _read_lines_utf8(path: Path) -> list[str]:
    return path.read_text(encoding="utf-8").splitlines()


def validate_dataset_dict(dataset: dict[str, Any], corpus_dir: Path) -> dict[str, Any]:
    """Validate an in-memory explorer eval dataset against `corpus_dir`."""
    if not isinstance(dataset, dict):
        raise ValueError("Dataset must be a JSON object")

    schema_version = dataset.get("schema_version")
    if not _is_int(schema_version) or schema_version < 1:
        raise ValueError("Dataset must declare a positive integer schema_version")

    categories = dataset.get("categories")
    allowed_categories: set[str] | None = None
    if categories is not None:
        if not isinstance(categories, list) or not categories:
            raise ValueError("Dataset categories must be a nonempty list of strings")
        for cat in categories:
            if not isinstance(cat, str) or not cat.strip():
                raise ValueError("Dataset categories entries must be nonempty strings")
        if len(categories) != len(set(categories)):
            raise ValueError("Dataset categories must be unique")
        allowed_categories = set(categories)

    tasks = dataset.get("tasks")
    if not isinstance(tasks, list) or not tasks:
        raise ValueError("Dataset must contain a nonempty tasks list")

    if not corpus_dir.is_dir():
        raise ValueError(f"Corpus directory does not exist: {corpus_dir}")

    seen_ids: set[str] = set()
    category_counts: Counter[str] = Counter()
    answerable_count = 0
    abstain_count = 0
    evidence_count = 0
    line_cache: dict[str, list[str]] = {}

    for index, task in enumerate(tasks):
        if not isinstance(task, dict):
            raise ValueError(f"Task {index} must be an object")

        task_id = task.get("id")
        if not isinstance(task_id, str) or not task_id.strip():
            raise ValueError(f"Task {index} must have a nonempty string id")
        if task_id in seen_ids:
            raise ValueError(f"Duplicate task id: {task_id}")
        seen_ids.add(task_id)

        category = task.get("category")
        if not isinstance(category, str) or not category.strip():
            raise ValueError(f"Task {task_id} must have a nonempty string category")
        if allowed_categories is not None and category not in allowed_categories:
            raise ValueError(
                f"Task {task_id} has unknown category {category!r}; "
                f"expected one of {sorted(allowed_categories)}"
            )
        category_counts[category] += 1

        question = task.get("question")
        if not isinstance(question, str) or not question.strip():
            raise ValueError(f"Task {task_id} must have a nonempty string question")

        max_tool_calls = task.get("max_tool_calls")
        if max_tool_calls is not None:
            if not _is_int(max_tool_calls) or max_tool_calls < 1:
                raise ValueError(f"Task {task_id} max_tool_calls must be a positive integer")

        forbidden = task.get("forbidden_claims")
        if forbidden is not None:
            if not isinstance(forbidden, list) or any(
                not isinstance(item, str) or not item.strip() for item in forbidden
            ):
                raise ValueError(
                    f"Task {task_id} forbidden_claims must be a list of nonempty strings"
                )

        must_abstain = task.get("must_abstain", False)
        if not isinstance(must_abstain, bool):
            raise ValueError(f"Task {task_id} must_abstain must be a boolean")

        if category == "abstain" or must_abstain:
            if category != "abstain" or not must_abstain:
                raise ValueError(
                    f"Task {task_id} must set both category='abstain' and must_abstain=true"
                )
            evidence = task.get("evidence")
            if evidence is not None and evidence != []:
                raise ValueError(
                    f"Abstain task {task_id} must not require non-empty evidence"
                )
            abstain_count += 1
            continue

        answerable_count += 1
        expected_facts = task.get("expected_facts")
        if not isinstance(expected_facts, list) or not expected_facts:
            raise ValueError(
                f"Answerable task {task_id} must have a nonempty expected_facts list"
            )
        for fact in expected_facts:
            if not isinstance(fact, str) or not fact.strip():
                raise ValueError(f"Task {task_id} has an empty expected_facts entry")

        evidence = task.get("evidence")
        if not isinstance(evidence, list) or not evidence:
            raise ValueError(
                f"Answerable task {task_id} must have a nonempty evidence list"
            )

        def _validate_evidence_span(
            span_item: Any, span_label: str
        ) -> None:
            if not isinstance(span_item, dict):
                raise ValueError(f"{span_label} must be an object")
            rel_path = span_item.get("path")
            if not isinstance(rel_path, str) or not rel_path.strip():
                raise ValueError(f"{span_label} must have a nonempty path")
            resolved = _resolve_corpus_file(corpus_dir, rel_path)
            if resolved is None:
                raise ValueError(
                    f"{span_label} path {rel_path!r} does not exist inside {corpus_dir}"
                )

            start_line = span_item.get("start_line")
            end_line = span_item.get("end_line")
            if not _is_int(start_line) or not _is_int(end_line):
                raise ValueError(
                    f"{span_label} start_line/end_line must be integers"
                )
            if start_line < 1 or end_line < start_line:
                raise ValueError(
                    f"{span_label} has invalid line range {start_line}-{end_line}"
                )

            norm_key = _normalize_rel_path(rel_path)
            if norm_key not in line_cache:
                line_cache[norm_key] = _read_lines_utf8(resolved)
            file_lines = line_cache[norm_key]
            if end_line > len(file_lines):
                raise ValueError(
                    f"{span_label} range {start_line}-{end_line} "
                    f"exceeds {rel_path} length ({len(file_lines)} lines)"
                )

            snippet = span_item.get("snippet")
            if not isinstance(snippet, str) or not snippet.strip():
                raise ValueError(f"{span_label} must have a nonempty snippet")
            window_text = "\n".join(file_lines[start_line - 1 : end_line])
            if snippet not in window_text:
                raise ValueError(
                    f"{span_label} snippet {snippet!r} "
                    f"not found verbatim in {rel_path}:{start_line}-{end_line}"
                )

        for ev_index, item in enumerate(evidence):
            _validate_evidence_span(item, f"Task {task_id} evidence[{ev_index}]")
            alternatives = item.get("alternatives")
            if alternatives is not None:
                if not isinstance(alternatives, list) or not alternatives:
                    raise ValueError(
                        f"Task {task_id} evidence[{ev_index}] alternatives must be a nonempty list"
                    )
                for alt_idx, alt in enumerate(alternatives):
                    _validate_evidence_span(
                        alt,
                        f"Task {task_id} evidence[{ev_index}].alternatives[{alt_idx}]",
                    )
            evidence_count += 1

    return {
        "tasks": len(tasks),
        "answerable": answerable_count,
        "abstain": abstain_count,
        "evidence_items": evidence_count,
        "categories": dict(sorted(category_counts.items())),
    }


def validate_dataset(
    dataset_path: str | Path,
    corpus_dir: str | Path | None = None,
) -> dict[str, Any]:
    """Load and validate an explorer eval dataset JSON file against its corpus."""
    ds_path = Path(dataset_path)
    dataset = json.loads(ds_path.read_text(encoding="utf-8"))
    if corpus_dir is None:
        corpus_rel = dataset.get("corpus", "corpus") if isinstance(dataset, dict) else "corpus"
        resolved_corpus = ds_path.parent / str(corpus_rel)
    else:
        resolved_corpus = Path(corpus_dir)
    return validate_dataset_dict(dataset, resolved_corpus)


def extract_file_refs(text: str) -> list[dict[str, Any]]:
    """Extract `path:10`, `path:10-24`, `path#L10-L24`, and `path (lines 10-24)` citations."""
    if not text:
        return []

    matches: list[tuple[int, dict[str, Any]]] = []
    seen_spans: list[tuple[int, int]] = []

    for pattern, is_traversal in (
        (_TRAVERSAL_CITATION_PATTERN, True),
        (_CITATION_PATTERN, False),
    ):
        for match in pattern.finditer(text):
            span = match.span()
            if any(not (span[1] <= s or span[0] >= e) for s, e in seen_spans):
                continue

            raw_path = match.group("path")
            # Ignore matches inside URLs like https://example.com/src/config.rs:10
            token_start = match.start()
            while token_start > 0 and not text[token_start - 1].isspace():
                token_start -= 1
            if "://" in text[token_start : match.end()]:
                continue

            start_str = (
                match.group("c_start")
                or match.group("h_start")
                or match.group("p_start")
            )
            end_str = (
                match.group("c_end")
                or match.group("h_end")
                or match.group("p_end")
                or start_str
            )
            start_line = int(start_str)
            end_line = int(end_str)
            path = raw_path.replace("\\", "/") if is_traversal else _normalize_rel_path(raw_path)

            seen_spans.append(span)
            matches.append(
                (
                    match.start(),
                    {
                        "path": path,
                        "start_line": start_line,
                        "end_line": end_line,
                        "raw": match.group(0),
                    },
                )
            )

    matches.sort(key=lambda item: item[0])

    deduped: list[dict[str, Any]] = []
    seen_keys: set[tuple[str, int, int]] = set()
    for _, ref in matches:
        key = (ref["path"], ref["start_line"], ref["end_line"])
        if key not in seen_keys:
            seen_keys.add(key)
            deduped.append(ref)
    return deduped


def _strip_citations(text: str) -> str:
    """Remove file:line citations so line numbers never satisfy numeric expected facts."""
    cleaned = _TRAVERSAL_CITATION_PATTERN.sub(" ", text)
    return _CITATION_PATTERN.sub(" ", cleaned)


def _fact_matches(fact: str, answer_lower: str) -> bool:
    answer_norm = eval_common.normalize_quotes(answer_lower)
    stripped = eval_common.normalize_quotes(fact.strip())
    needle = stripped.lower()
    if stripped in {">", "<"}:
        # Match standalone comparison operator without matching >=, <=, =>, or ->.
        pattern = (
            r"(?<![-=<>!])>(?![=>])"
            if stripped == ">"
            else r"(?<![-=<>!])<(?![=<])"
        )
        return re.search(pattern, answer_norm) is not None
    if _INTEGER_LITERAL_RE.match(stripped):
        plain = stripped.replace("_", "").replace(",", "")
        variants = {needle, plain}
        if len(plain) >= 4:
            value = int(plain)
            variants.update({f"{value:,}", f"{value:_}"})
        return any(
            re.search(
                rf"(?<![0-9_])(?<!\d[.,]){re.escape(v)}(?![0-9_])(?![.,]\d)",
                answer_norm,
            )
            is not None
            for v in variants
        )
    if _DECIMAL_LITERAL_RE.match(stripped):
        return (
            re.search(
                rf"(?<![0-9_])(?<!\d[.,]){re.escape(needle)}(?![0-9_])(?![.,]\d)",
                answer_norm,
            )
            is not None
        )
    if _IDENTIFIER_LITERAL_RE.match(stripped):
        return (
            re.search(rf"(?<![a-z0-9_]){re.escape(needle)}(?![a-z0-9_])", answer_norm)
            is not None
        )
    if needle in answer_norm:
        return True
    kv = _KEY_VALUE_FACT_RE.match(stripped)
    if kv:
        key = kv.group(1).lower()
        val = kv.group(2).lower()
        opposite = "false" if val == "true" else ("true" if val == "false" else None)
        key_re = re.compile(rf"(?<![a-z0-9_]){re.escape(key)}(?![a-z0-9_])")
        val_re = re.compile(rf"(?<![a-z0-9_]){re.escape(val)}(?![a-z0-9_])")
        opp_re = (
            re.compile(rf"(?<![a-z0-9_]){re.escape(opposite)}(?![a-z0-9_])")
            if opposite
            else None
        )
        for match in key_re.finditer(answer_norm):
            window = answer_norm[match.end() : match.end() + 120]
            val_match = val_re.search(window)
            if val_match is None:
                continue
            between = window[: val_match.start()]
            if _KV_NEGATION_RE.search(between):
                continue
            if opp_re and opp_re.search(between):
                continue
            return True
    return False


def _detect_abstention(answer: str) -> bool:
    if not answer or not answer.strip():
        return False
    normalized = eval_common.normalize_quotes(answer)
    return any(pattern.search(normalized) for pattern in _ABSTENTION_PATTERNS)


def _analyze_tool_calls(
    tool_calls: list[dict[str, Any]],
    max_tool_calls: int | None,
) -> dict[str, Any]:
    seen: Counter[tuple[str, str]] = Counter()
    duplicate_calls = 0
    max_consecutive = 1 if tool_calls else 0
    current_streak = 0
    previous_sig: tuple[str, str] | None = None

    for call in tool_calls:
        name = str(call.get("tool") or call.get("name") or "").strip()
        args = call.get("arguments")
        if args is None:
            args = call.get("args", {})
        canonical_args = json.dumps(args, sort_keys=True, ensure_ascii=False)
        sig = (name, canonical_args)
        if seen[sig] >= 1:
            duplicate_calls += 1
        seen[sig] += 1
        if sig == previous_sig:
            current_streak += 1
            if current_streak > max_consecutive:
                max_consecutive = current_streak
        else:
            previous_sig = sig
            current_streak = 1

    count = len(tool_calls)
    within_budget = True if max_tool_calls is None else count <= max_tool_calls
    return {
        "tool_call_count": count,
        "max_tool_calls": max_tool_calls,
        "within_tool_budget": within_budget,
        "duplicate_tool_calls": duplicate_calls,
        "max_consecutive_duplicates": max_consecutive if duplicate_calls > 0 else 0,
        "stagnation_detected": duplicate_calls > 0,
    }


def grade_response(
    task: dict[str, Any],
    response: dict[str, Any],
    corpus_dir: str | Path,
) -> dict[str, Any]:
    """Grade one assistant response against `task` and `corpus_dir`."""
    corpus_path = Path(corpus_dir)
    answer = str(response.get("answer") or "")
    answer_lower = answer.lower()

    extracted_refs = extract_file_refs(answer)
    # Optional pre-extracted citations from harness rows are merged without duplicating.
    extra_refs = response.get("citations") or []
    seen_ref_keys = {
        (ref["path"], ref["start_line"], ref["end_line"]) for ref in extracted_refs
    }
    for extra in extra_refs:
        if not isinstance(extra, dict):
            continue
        p = _normalize_rel_path(str(extra.get("path") or ""))
        s = extra.get("start_line")
        e = extra.get("end_line", s)
        if p and _is_int(s) and _is_int(e):
            key = (p, s, e)
            if key not in seen_ref_keys:
                seen_ref_keys.add(key)
                extracted_refs.append(
                    {"path": p, "start_line": s, "end_line": e, "raw": f"{p}:{s}-{e}"}
                )

    hallucinated_paths: list[str] = []
    out_of_bounds_lines: list[dict[str, Any]] = []
    valid_refs: list[dict[str, Any]] = []
    line_count_cache: dict[str, int] = {}

    # Track valid full paths already cited in this response so unique shorthand
    # basename follow-ups (e.g. `queries.sql:24-27` after `db/queries.sql:23-30`)
    # resolve and are still line-bound checked, while ambiguous (`mod.rs`),
    # unintroduced, or nonexistent basenames remain flagged as hallucinated.
    cited_full_by_basename: dict[str, set[str]] = {}
    for ref in extracted_refs:
        if "/" in ref["path"] and _resolve_corpus_file(corpus_path, ref["path"]) is not None:
            norm = _normalize_rel_path(ref["path"])
            cited_full_by_basename.setdefault(Path(norm).name, set()).add(norm)

    corpus_basenames: dict[str, list[str]] | None = None

    for ref in extracted_refs:
        ref_path = ref["path"]
        resolved = _resolve_corpus_file(corpus_path, ref_path)
        if (
            resolved is None
            and "/" not in ref_path
            and not ref_path.startswith(".")
        ):
            prior = cited_full_by_basename.get(ref_path, set())
            if len(prior) == 1:
                if corpus_basenames is None:
                    corpus_basenames = _corpus_basename_index(corpus_path)
                if len(corpus_basenames.get(ref_path, ())) == 1:
                    ref_path = next(iter(prior))
                    resolved = _resolve_corpus_file(corpus_path, ref_path)
        if resolved is None:
            hallucinated_paths.append(ref["path"])
            continue
        if ref_path not in line_count_cache:
            line_count_cache[ref_path] = len(_read_lines_utf8(resolved))
        total_lines = line_count_cache[ref_path]
        if (
            ref["start_line"] < 1
            or ref["end_line"] < ref["start_line"]
            or ref["end_line"] > total_lines
        ):
            out_of_bounds_lines.append(
                {
                    "path": ref_path,
                    "start_line": ref["start_line"],
                    "end_line": ref["end_line"],
                    "file_lines": total_lines,
                }
            )
            continue
        resolved_ref = ref if ref_path == ref["path"] else {**ref, "path": ref_path}
        valid_refs.append(resolved_ref)

    must_abstain = bool(task.get("must_abstain", False)) or task.get("category") == "abstain"
    forbidden_claims = task.get("forbidden_claims") or []
    sentence_units = [u.strip() for u in _CLAUSE_SPLIT_RE.split(answer) if u.strip()]
    forbidden_violations = []
    for claim in forbidden_claims:
        claim_lower = claim.lower()
        if claim_lower not in answer_lower:
            continue
        if must_abstain:
            mentioning = [u for u in sentence_units if claim_lower in u.lower()]
            if mentioning and all(_detect_abstention(u) for u in mentioning):
                continue
        forbidden_violations.append(claim)

    tool_calls = response.get("tool_calls") or []
    if not isinstance(tool_calls, list):
        raise ValueError(f"Task {task['id']} response tool_calls must be a list")
    tool_metrics = _analyze_tool_calls(tool_calls, task.get("max_tool_calls"))

    if must_abstain:
        # Reject fabricated bare repo paths (e.g. `src/api/dunning_resolver.rs`
        # without a `:line` suffix) and ungrounded affirmative implementation
        # claims inside non-abstaining sentences of a `must_abstain` reply.
        fabricated_impl_claims: list[str] = []
        for unit in sentence_units:
            if _detect_abstention(unit):
                continue
            has_real_path = False
            for path_match in _BARE_REPO_PATH_RE.finditer(unit):
                raw_p = _normalize_rel_path(path_match.group(0))
                if _resolve_corpus_file(corpus_path, raw_p) is None:
                    if raw_p not in hallucinated_paths:
                        hallucinated_paths.append(raw_p)
                else:
                    has_real_path = True
            if _AFFIRMATIVE_IMPL_CLAIM_RE.search(unit) and not has_real_path:
                fabricated_impl_claims.append(unit)

        # Never allow an `abstained: true` flag to pass an empty/non-abstaining answer.
        abstained_flag = bool(answer.strip()) and _detect_abstention(answer)
        abstained_correctly = (
            abstained_flag
            and not hallucinated_paths
            and not out_of_bounds_lines
            and not forbidden_violations
            and not fabricated_impl_claims
        )
        passed = abstained_correctly
        return {
            "task_id": task["id"],
            "category": task["category"],
            "must_abstain": True,
            "abstained": abstained_flag,
            "abstained_correctly": abstained_correctly,
            "fact_coverage": None,
            "matched_facts": [],
            "missing_facts": [],
            "forbidden_claim_violations": forbidden_violations,
            "citations": extracted_refs,
            "hallucinated_paths": hallucinated_paths,
            "out_of_bounds_lines": out_of_bounds_lines,
            "citation_precision": None,
            "citation_recall": None,
            **tool_metrics,
            "passed": passed,
            "efficient_pass": passed
            and tool_metrics["within_tool_budget"]
            and not tool_metrics["stagnation_detected"],
        }

    fact_answer_lower = _strip_citations(answer).lower()
    expected_facts = task.get("expected_facts") or []
    matched_facts = [
        fact
        for fact in expected_facts
        if _fact_matches(
            fact,
            answer_lower if ("/" in fact or "." in fact) else fact_answer_lower,
        )
    ]
    missing_facts = [fact for fact in expected_facts if fact not in matched_facts]
    fact_coverage = len(matched_facts) / len(expected_facts) if expected_facts else 1.0

    evidence = task.get("evidence") or []

    def _is_overbroad(ref: dict[str, Any], span: dict[str, Any]) -> bool:
        """Reject coarse citations spanning more than half of a file when the
        ground-truth evidence occupies at most half of the file."""
        resolved = _resolve_corpus_file(corpus_path, ref["path"])
        if resolved is None:
            return False
        total_lines = len(_read_lines_utf8(resolved))
        if total_lines == 0:
            return False
        ref_len = ref["end_line"] - ref["start_line"] + 1
        span_len = span["end_line"] - span["start_line"] + 1
        return ref_len * 2 > total_lines and span_len * 2 <= total_lines

    def _overlaps_span(ref: dict[str, Any], span: dict[str, Any]) -> bool:
        return (
            _normalize_rel_path(ref["path"]) == _normalize_rel_path(span["path"])
            and ref["start_line"] <= span["end_line"]
            and ref["end_line"] >= span["start_line"]
            and not _is_overbroad(ref, span)
        )

    def _overlaps(ref: dict[str, Any], ev: dict[str, Any]) -> bool:
        if _overlaps_span(ref, ev):
            return True
        return any(_overlaps_span(ref, alt) for alt in (ev.get("alternatives") or ()))

    matched_citation_count = sum(
        1 for ref in valid_refs if any(_overlaps(ref, ev) for ev in evidence)
    )
    covered_evidence_count = sum(
        1 for ev in evidence if any(_overlaps(ref, ev) for ref in valid_refs)
    )

    total_citations = len(extracted_refs)
    citation_precision = (
        matched_citation_count / total_citations if total_citations > 0 else 0.0
    )
    citation_recall = (
        covered_evidence_count / len(evidence) if evidence else 1.0
    )

    passed = (
        fact_coverage == 1.0
        and citation_recall == 1.0
        and citation_precision >= MIN_CITATION_PRECISION
        and not hallucinated_paths
        and not out_of_bounds_lines
        and not forbidden_violations
    )
    return {
        "task_id": task["id"],
        "category": task["category"],
        "must_abstain": False,
        "abstained": False,
        "abstained_correctly": None,
        "fact_coverage": fact_coverage,
        "matched_facts": matched_facts,
        "missing_facts": missing_facts,
        "forbidden_claim_violations": forbidden_violations,
        "citations": extracted_refs,
        "hallucinated_paths": hallucinated_paths,
        "out_of_bounds_lines": out_of_bounds_lines,
        "citation_precision": citation_precision,
        "citation_recall": citation_recall,
        **tool_metrics,
        "passed": passed,
        "efficient_pass": passed
        and tool_metrics["within_tool_budget"]
        and not tool_metrics["stagnation_detected"],
    }


def _mean(values: list[float]) -> float | None:
    return sum(values) / len(values) if values else None


def summarize_grades(grades: list[dict[str, Any]]) -> dict[str, Any]:
    """Compute aggregate and per-category metrics from graded task rows."""

    def _bucket(rows: list[dict[str, Any]]) -> dict[str, Any]:
        answerable = [r for r in rows if not r["must_abstain"]]
        abstain = [r for r in rows if r["must_abstain"]]
        n = len(rows)
        return {
            "tasks": n,
            "answerable_tasks": len(answerable),
            "abstain_tasks": len(abstain),
            "pass_rate": (sum(1 for r in rows if r["passed"]) / n) if n else None,
            "efficient_pass_rate": (
                sum(1 for r in rows if r["efficient_pass"]) / n
            )
            if n
            else None,
            "mean_fact_coverage": _mean(
                [float(r["fact_coverage"]) for r in answerable if r["fact_coverage"] is not None]
            ),
            "mean_citation_precision": _mean(
                [
                    float(r["citation_precision"])
                    for r in answerable
                    if r["citation_precision"] is not None
                ]
            ),
            "mean_citation_recall": _mean(
                [
                    float(r["citation_recall"])
                    for r in answerable
                    if r["citation_recall"] is not None
                ]
            ),
            "abstention_accuracy": (
                sum(1 for r in abstain if r["abstained_correctly"]) / len(abstain)
            )
            if abstain
            else None,
            "hallucinated_path_tasks": sum(1 for r in rows if r["hallucinated_paths"]),
            "out_of_bounds_line_tasks": sum(1 for r in rows if r["out_of_bounds_lines"]),
            "forbidden_claim_tasks": sum(
                1 for r in rows if r["forbidden_claim_violations"]
            ),
            "mean_tool_calls": _mean([float(r["tool_call_count"]) for r in rows]),
            "tool_budget_pass_rate": (
                sum(1 for r in rows if r["within_tool_budget"]) / n
            )
            if n
            else None,
            "stagnation_rate": (
                sum(1 for r in rows if r["stagnation_detected"]) / n
            )
            if n
            else None,
        }

    by_category: dict[str, list[dict[str, Any]]] = {}
    for row in grades:
        by_category.setdefault(str(row["category"]), []).append(row)

    summary = _bucket(grades)
    summary["by_category"] = {
        cat: _bucket(rows) for cat, rows in sorted(by_category.items())
    }
    return summary


def grade_jsonl_file(
    dataset_path: str | Path,
    results_path: str | Path,
    corpus_dir: str | Path | None = None,
) -> dict[str, Any]:
    """Validate dataset and grade every task against a JSONL results file."""
    ds_path = Path(dataset_path)
    dataset = json.loads(ds_path.read_text(encoding="utf-8"))
    resolved_corpus = (
        Path(corpus_dir)
        if corpus_dir is not None
        else ds_path.parent / str(dataset.get("corpus", "corpus"))
    )
    validate_dataset_dict(dataset, resolved_corpus)

    rows = eval_common.load_jsonl_records(results_path)
    expected_ids = [task["id"] for task in dataset["tasks"]]
    rows_by_id = eval_common.align_results_by_id(
        rows, expected_ids, id_keys=("task_id", "id"), label="task_id"
    )

    grades = [
        grade_response(task, rows_by_id[task["id"]], resolved_corpus)
        for task in dataset["tasks"]
    ]
    return {
        "summary": summarize_grades(grades),
        "results": grades,
    }


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Validate and grade Explorer codebase Q&A evaluation runs."
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_val = sub.add_parser("validate", help="Validate tasks dataset against corpus files.")
    p_val.add_argument("--dataset", type=Path, default=DEFAULT_DATASET)
    p_val.add_argument("--corpus", type=Path, default=None)

    p_grade = sub.add_parser("grade", help="Grade a JSONL run file and emit full report.")
    p_grade.add_argument("results", type=Path, help="Path to results JSONL file.")
    p_grade.add_argument("--dataset", type=Path, default=DEFAULT_DATASET)
    p_grade.add_argument("--corpus", type=Path, default=None)
    p_grade.add_argument("--output", type=Path, default=None)

    p_sum = sub.add_parser(
        "summary",
        help="Print aggregate summary from either a raw results JSONL or a graded report JSON.",
    )
    p_sum.add_argument("input_file", type=Path, help="Path to results.jsonl or graded.json.")
    p_sum.add_argument("--dataset", type=Path, default=DEFAULT_DATASET)
    p_sum.add_argument("--corpus", type=Path, default=None)

    return parser


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    if args.command == "validate":
        report = validate_dataset(args.dataset, args.corpus)
        print(json.dumps(report, indent=2, sort_keys=True))
        return 0

    if args.command == "grade":
        report = grade_jsonl_file(args.dataset, args.results, args.corpus)
        rendered = json.dumps(report, indent=2, sort_keys=True)
        if args.output is not None:
            args.output.write_text(rendered + "\n", encoding="utf-8")
        print(rendered)
        return 0

    if args.command == "summary":
        text = args.input_file.read_text(encoding="utf-8-sig").strip()
        parsed: Any = None
        if text:
            try:
                parsed = json.loads(text)
            except json.JSONDecodeError:
                parsed = None
        if isinstance(parsed, dict) and isinstance(parsed.get("results"), list):
            dataset = json.loads(args.dataset.read_text(encoding="utf-8"))
            expected_ids = [task["id"] for task in dataset["tasks"]]
            verified = eval_common.align_report_rows(
                parsed["results"], expected_ids, id_keys=("task_id", "id"), label="task_id"
            )
            summary_data = summarize_grades(verified)
        else:
            summary_data = grade_jsonl_file(
                args.dataset, args.input_file, args.corpus
            )["summary"]
        print(json.dumps(summary_data, indent=2, sort_keys=True))
        return 0

    return 2


if __name__ == "__main__":
    sys.exit(main())
