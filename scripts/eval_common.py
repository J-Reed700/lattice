"""Shared, dependency-free JSONL, alignment, and text helpers for eval graders.

Kept separate from `eval_integrity.py` so updates here never perturb the
`chat_rag_eval --resume` harness hash.
"""
from __future__ import annotations

import json
from pathlib import Path
from typing import Any, Iterable, Sequence

_QUOTE_TRANSLATION = str.maketrans(
    {
        "\u2018": "'",
        "\u2019": "'",
        "\u02bc": "'",
        "\u201c": '"',
        "\u201d": '"',
    }
)


def normalize_quotes(text: str) -> str:
    """Fold curly/typographic apostrophes and quotes to ASCII equivalents."""
    return text.translate(_QUOTE_TRANSLATION)


def load_jsonl_records(path: str | Path) -> list[dict[str, Any]]:
    """Load non-empty JSON object rows from a UTF-8 JSONL file (tolerating a UTF-8 BOM)."""
    rows: list[dict[str, Any]] = []
    with open(path, "r", encoding="utf-8-sig") as handle:
        for line_no, raw_line in enumerate(handle, start=1):
            stripped = raw_line.strip()
            if not stripped:
                continue
            try:
                row = json.loads(stripped)
            except json.JSONDecodeError as exc:
                raise ValueError(f"{path}:{line_no}: invalid JSON: {exc}") from exc
            if not isinstance(row, dict):
                raise ValueError(
                    f"{path}:{line_no}: each JSONL row must be a JSON object"
                )
            rows.append(row)
    return rows


def align_results_by_id(
    rows: Sequence[Any],
    expected_ids: Iterable[str],
    *,
    id_keys: tuple[str, ...] = ("case_id", "id"),
    label: str = "case_id",
) -> dict[str, dict[str, Any]]:
    """Align result rows against `expected_ids`, rejecting duplicates, unknown IDs, and missing IDs."""
    expected_list = list(expected_ids)
    expected_set = set(expected_list)
    by_id: dict[str, dict[str, Any]] = {}
    for idx, row in enumerate(rows):
        if not isinstance(row, dict):
            raise ValueError(f"Row {idx} must be a JSON object")
        rec_id: str | None = None
        for key in id_keys:
            val = row.get(key)
            if isinstance(val, str) and val.strip():
                rec_id = val.strip()
                break
        if rec_id is None:
            raise ValueError(f"Row {idx} is missing required {label}")
        if rec_id in by_id:
            raise ValueError(f"Duplicate result for {label} {rec_id!r}")
        by_id[rec_id] = row

    unknown = sorted(set(by_id) - expected_set)
    if unknown:
        raise ValueError(f"Results contain unknown {label}(s): {unknown}")
    missing = sorted(expected_set - set(by_id))
    if missing:
        raise ValueError(f"Results are missing {label}(s): {missing}")
    return {rec_id: by_id[rec_id] for rec_id in expected_list}


def align_report_rows(
    rows: Sequence[Any],
    expected_ids: Iterable[str],
    *,
    id_keys: tuple[str, ...] = ("case_id", "id"),
    label: str = "case_id",
) -> list[dict[str, Any]]:
    """Verify full dataset coverage of a graded report's per-case rows in canonical order."""
    expected_list = list(expected_ids)
    aligned = align_results_by_id(rows, expected_list, id_keys=id_keys, label=label)
    return [aligned[rec_id] for rec_id in expected_list]
