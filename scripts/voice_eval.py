#!/usr/bin/env python3
"""Offline voice pipeline evaluation harness: technical STT WER/CER/term recall
and markdown-to-TTS chunking integrity.

Stdlib only. Validates `evals/voice/cases-v1.json`, computes exact Levenshtein
WER/CER and technical-term recall for Whisper STT transcripts, grades TTS chunk
lists against Lattice's speech-chunking invariants (mirrors
`src/features/speech/model/speechText.ts` and Kokoro's 510-phoneme forward-pass
window), and provides CLI subcommands for validate, grade-stt, grade-tts, and
summary.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import sys
from typing import Any, Mapping, Sequence
import unicodedata

sys.path.insert(0, str(Path(__file__).resolve().parent))
import eval_common

SCHEMA_ID = "lattice-voice-eval/1"
DEFAULT_DATASET = Path(__file__).resolve().parents[1] / "evals" / "voice" / "cases-v1.json"

# Kokoro-82M's ALBERT encoder has a hard 512-position window (MAX_PHONEMES = 510
# in `crates/lattice-desktop/src/features/speech/engine/kokoro/mod.rs`);
# Lattice's `speechChunks` bounds each IPC utterance to 300 chars (`target = 220`)
# so G2P expansion stays within one forward pass.
DEFAULT_TTS_MAX_CHARS = 300
DEFAULT_TTS_TARGET_CHARS = 220

# Whisper repetition-loop compression-ratio threshold (mirrors
# `crates/lattice-desktop/src/features/transcription/engine/whisper/decode.rs`).
WHISPER_COMPRESSION_RATIO_THRESHOLD = 2.4

VALID_STT_CATEGORIES = frozenset(
    {
        "rust_code",
        "typescript_web",
        "ai_systems",
        "versions_flags",
        "cli_paths",
        "medical_financial",
    }
)

VALID_TTS_CATEGORIES = frozenset(
    {
        "decimals_versions",
        "abbreviations",
        "code_blocks",
        "citations_links",
        "lists_tables",
        "markdown_formatting",
        "long_sentences",
        "mixed_technical",
    }
)

# Outer sentence punctuation stripped per token during WER/CER normalization.
# Deliberately preserves intra-token and technical prefix/suffix characters
# (`-`, `/`, `~`, `$`, `%`, `#`, `<`, `>`, `:`, `_`, `.`).
_EDGE_PUNCT = ".,!?;:\"'()[]{}"

# Baseline TTS markdown-stripping regexes (mirrors `src/features/speech/model/speechText.ts`,
# extended to strip `[s1]` source citation markers).
_FENCE_RE = re.compile(r"^\s*(```|~~~)")
_DISPLAY_MATH_RE = re.compile(r"\$\$[\s\S]*?\$\$")
_INLINE_MATH_RE = re.compile(r"(^|[^\\$\w])\$(?![\s\d])[^$\n]*?[^\s$]\$(?!\d)")
_HTML_TAG_RE = re.compile(r"</?[a-zA-Z][^>]*>")
_IMAGE_RE = re.compile(r"!\[[^\]]*\]\([^)]*\)")
_LINK_RE = re.compile(r"\[([^\]]+)\]\((?:[^()\s]+|\([^)]*\))*(?:\s+\"[^\"]*\")?\)")
_AUTOLINK_RE = re.compile(r"<(?:https?|mailto):[^>\s]+>")
_BARE_URL_RE = re.compile(r"\b(?:https?://|www\.)[^\s<>()]+[^\s<>().,;:!?'\"\)\]]")
_CITATION_RE = re.compile(r"\s?\[(?:\^?\d{1,5}|s\d{1,5})(?:\s*[,–-]\s*s?\d{1,5})*\]", re.IGNORECASE)
_FOOTNOTE_DEF_RE = re.compile(r"^\s*\[\^[^\]]+\]:.*$", re.MULTILINE)
_INLINE_CODE_RE = re.compile(r"`([^`\n]+)`")
_CODE_LIKE_RE = re.compile(r"[{}();=<>[\]]|=>|::")
_TIME_RE = re.compile(r"\b(\d{1,2}):(\d{2})\b")
_SENTENCE_END_RE = re.compile(r"([.!?…]+)([\"'”’)\]]*)(?=\s|$)")

_ABBREVIATIONS = frozenset(
    {
        "e.g",
        "i.e",
        "etc",
        "vs",
        "cf",
        "al",
        "dr",
        "mr",
        "mrs",
        "ms",
        "prof",
        "fig",
        "approx",
        "st",
        "ph.d",
    }
)

# Abbreviations that never terminate an English clause on their own.
# `No.` is excluded here and checked via `_NUMBER_ABBREV_RE` only when followed
# by a digit, matching `src/features/speech/model/speechText.ts`.
_NON_TERMINAL_ABBREV_RE = re.compile(
    r"(?:^|\s)(?:dr|mr|mrs|ms|prof|e\.g|i\.e|vs|cf|fig|approx|st)\.$",
    re.IGNORECASE,
)
_NUMBER_ABBREV_RE = re.compile(r"(?:^|\s)no\.$", re.IGNORECASE)
# Abbreviations that can appear mid-sentence (flagged when next chunk starts lowercase).
_CONTEXT_ABBREV_RE = re.compile(
    r"(?:^|\s)(?:etc|u\.s|u\.k|al|ph\.d)\.$",
    re.IGNORECASE,
)

_TRAILING_DECIMAL_RE = re.compile(r"\d\.$")
_LEADING_DIGIT_RE = re.compile(r"^\d")

_GENERIC_SYNTAX_LEAKS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("fenced_code", re.compile(r"```|~~~")),
    ("citation_marker", re.compile(r"\[(?:\^?\d{1,5}|s\d{1,5})(?:\s*[,–-]\s*s?\d{1,5})*\]", re.IGNORECASE)),
    ("raw_url", re.compile(r"(?:https?://|www\.)\S+", re.IGNORECASE)),
    ("markdown_link_or_image", re.compile(r"!?\[[^\]]+\]\([^)]+\)")),
    ("raw_heading", re.compile(r"(?:^|\n)#{1,6}\s")),
    ("raw_emphasis_or_math", re.compile(r"\*\*|__|~~|\$\$|`")),
)


def normalize_space(text: str) -> str:
    """Collapse internal whitespace to single spaces and strip ends."""
    return re.sub(r"\s+", " ", text).strip()


def _normalize_unicode(text: str) -> str:
    norm = unicodedata.normalize("NFKC", text)
    norm = norm.replace("\u2018", "'").replace("\u2019", "'")
    norm = norm.replace("\u201c", '"').replace("\u201d", '"')
    norm = norm.replace("\u2013", " ").replace("\u2014", " ")
    return norm


def normalize_words(text: str) -> list[str]:
    """Normalize text into a list of lowercased tokens for WER/CER calculation.

    Applies NFKC normalization, replaces typographic quotes/em-dashes, lowercases,
    and strips outer sentence punctuation while keeping internal technical symbols
    (dots in versions/decimals, slashes in paths, `--` CLI flags, `::`, `%`, `$`).
    """
    cleaned = _normalize_unicode(text).lower()
    tokens: list[str] = []
    for raw in cleaned.split():
        token = raw.strip(_EDGE_PUNCT)
        if token:
            tokens.append(token)
    return tokens


def levenshtein_distance(seq_a: Sequence[Any], seq_b: Sequence[Any]) -> int:
    """Exact Levenshtein edit distance between two sequences in O(min(m, n)) space."""
    if len(seq_a) < len(seq_b):
        seq_a, seq_b = seq_b, seq_a
    if not seq_b:
        return len(seq_a)
    prev = list(range(len(seq_b) + 1))
    for i, item_a in enumerate(seq_a, start=1):
        curr = [i]
        for j, item_b in enumerate(seq_b, start=1):
            cost = 0 if item_a == item_b else 1
            curr.append(min(curr[j - 1] + 1, prev[j] + 1, prev[j - 1] + cost))
        prev = curr
    return prev[-1]


def wer(reference: str, hypothesis: str) -> float:
    """Word Error Rate = edit_distance(ref_words, hyp_words) / len(ref_words).

    Returns 0.0 when both strings normalize to empty; 1.0 when reference is empty
    and hypothesis is non-empty.
    """
    ref_words = normalize_words(reference)
    hyp_words = normalize_words(hypothesis)
    if not ref_words:
        return 0.0 if not hyp_words else 1.0
    return levenshtein_distance(ref_words, hyp_words) / len(ref_words)


def cer(reference: str, hypothesis: str) -> float:
    """Character Error Rate over normalized space-joined tokens.

    Returns 0.0 when both strings normalize to empty; 1.0 when reference is empty
    and hypothesis is non-empty.
    """
    ref_text = " ".join(normalize_words(reference))
    hyp_text = " ".join(normalize_words(hypothesis))
    if not ref_text:
        return 0.0 if not hyp_text else 1.0
    return levenshtein_distance(ref_text, hyp_text) / len(ref_text)


def compression_ratio(text: str) -> float:
    """8-byte shingle compression ratio (mirrors Lattice's Whisper loop detector)."""
    raw = text.encode("utf-8")
    if len(raw) < 8:
        return 1.0
    distinct = {raw[i : i + 8] for i in range(len(raw) - 7)}
    return len(raw) / max(len(distinct), 1)


def _term_present(candidate: str, norm_hypothesis: str) -> bool:
    norm_cand = normalize_space(_normalize_unicode(candidate)).lower()
    if not norm_cand:
        return False
    pattern = re.compile(r"(?<![a-z0-9])" + re.escape(norm_cand) + r"(?![a-z0-9])")
    return bool(pattern.search(norm_hypothesis))


def technical_term_recall(
    terms: Sequence[str],
    hypothesis: str,
    equivalents: Mapping[str, Sequence[str]] | None = None,
) -> dict[str, Any]:
    """Compute preservation recall of domain/technical terms in `hypothesis`."""
    norm_hyp = normalize_space(_normalize_unicode(hypothesis)).lower()
    matched: list[str] = []
    missed: list[str] = []
    eq_map = equivalents or {}
    for term in terms:
        candidates = [term, *eq_map.get(term, ())]
        if any(_term_present(cand, norm_hyp) for cand in candidates):
            matched.append(term)
        else:
            missed.append(term)
    recall = (len(matched) / len(terms)) if terms else 1.0
    return {
        "recall": round(recall, 4),
        "matched": matched,
        "missed": missed,
        "total": len(terms),
    }


def grade_stt(case: Mapping[str, Any], transcript: str) -> dict[str, Any]:
    """Grade one Whisper STT transcript against a technical dictation case."""
    reference = str(case["reference"])
    wer_score = wer(reference, transcript)
    cer_score = cer(reference, transcript)
    term_stats = technical_term_recall(
        case["technical_terms"],
        transcript,
        case.get("equivalents"),
    )
    comp_ratio = compression_ratio(transcript)
    max_wer = float(case.get("max_wer", 0.15))
    min_term_recall = float(case.get("min_term_recall", 0.85))

    failures: list[str] = []
    if wer_score > max_wer:
        failures.append("wer_exceeds_threshold")
    if term_stats["recall"] < min_term_recall:
        failures.append("low_technical_term_recall")
    if comp_ratio > WHISPER_COMPRESSION_RATIO_THRESHOLD:
        failures.append("repetition_loop_detected")

    return {
        "case_id": case["id"],
        "category": case["category"],
        "passed": len(failures) == 0,
        "failures": failures,
        "wer": round(wer_score, 4),
        "cer": round(cer_score, 4),
        "term_recall": term_stats["recall"],
        "matched_terms": term_stats["matched"],
        "missed_terms": term_stats["missed"],
        "compression_ratio": round(comp_ratio, 4),
        "max_wer": max_wer,
        "min_term_recall": min_term_recall,
    }


# ---------------------------------------------------------------------------
# Baseline TTS text cleaner & chunker (Python mirror of `speechText.ts`)
# ---------------------------------------------------------------------------

def _close_sentence(line: str) -> str:
    return line if re.search(r"[.!?…:;]$", line) else f"{line}."


def _table_row(line: str) -> str | None:
    stripped = re.sub(r"^\s*\|", "", line)
    stripped = re.sub(r"\|\s*$", "", stripped)
    cells = [cell.strip() for cell in stripped.split("|")]
    if all(re.match(r"^:?-{2,}:?$", cell) or cell == "" for cell in cells):
        return None
    non_empty = [cell for cell in cells if cell]
    return _close_sentence(", ".join(non_empty)) if non_empty else None


def _without_fenced_code(text: str) -> str:
    fence: str | None = None
    kept: list[str] = []
    for line in text.split("\n"):
        match = _FENCE_RE.match(line)
        marker = match.group(1) if match else None
        if fence is None and marker is not None:
            fence = marker
            continue
        if fence is not None:
            if marker == fence:
                fence = None
            continue
        kept.append(line)
    return "\n".join(kept)


def speakable_text(markdown: str) -> str:
    """Convert assistant markdown into plain speakable paragraphs."""
    normalized = markdown.replace("\r\n", "\n").replace("\r", "\n")
    text = _without_fenced_code(normalized)
    text = _DISPLAY_MATH_RE.sub(" ", text)
    text = _INLINE_MATH_RE.sub(r"\1", text)
    text = _FOOTNOTE_DEF_RE.sub("", text)
    text = _IMAGE_RE.sub("", text)
    text = _LINK_RE.sub(r"\1", text)
    text = _AUTOLINK_RE.sub("", text)
    text = _BARE_URL_RE.sub("", text)
    text = _HTML_TAG_RE.sub("", text)
    text = _INLINE_CODE_RE.sub(
        lambda m: "" if (_CODE_LIKE_RE.search(m.group(1)) or len(m.group(1)) > 40) else m.group(1),
        text,
    )
    text = _CITATION_RE.sub("", text)
    text = _TIME_RE.sub(r"\1 \2", text)

    paragraphs: list[str] = []
    current: list[str] = []

    def flush() -> None:
        if current:
            paragraphs.append(" ".join(current))
            current.clear()

    for raw in text.split("\n"):
        line = raw.strip()
        if not line or re.match(r"^(?:[-*_]\s*){3,}$", line):
            flush()
            continue
        if line.startswith("|"):
            row = _table_row(line)
            if row:
                current.append(row)
            continue
        is_heading = bool(re.match(r"^#{1,6}\s+", line))
        is_list_item = bool(re.match(r"^(?:[-*+]|\d+[.)])\s+", line))
        line = re.sub(r"^>\s?", "", line)
        line = re.sub(r"^#{1,6}\s+", "", line)
        line = re.sub(r"^(?:[-*+]|\d+[.)])\s+(?:\[[ xX]\]\s+)?", "", line)
        line = re.sub(r"(\*\*|__|~~)(.+?)\1", r"\2", line)
        line = re.sub(r"(^|[^\w*])[*_]([^*_\n]+)[*_](?=[^\w*]|$)", r"\1\2", line)
        line = re.sub(r"[*_~#>|`]+", " ", line)
        line = re.sub(r"\s+", " ", line)
        line = re.sub(r"\s+([.,;:!?])", r"\1", line).strip()
        if not line:
            continue
        if is_heading or is_list_item:
            flush()
            current.append(_close_sentence(line))
            flush()
        else:
            current.append(line)
    flush()
    return "\n\n".join(paragraphs)


def _closes_sentence(before: str, after: str) -> bool:
    match = re.search(r"([A-Za-z.]+)$", before)
    word = match.group(1).lower() if match else ""
    if word == "no" and re.match(r"^\s+\d", after):
        return False
    if word in _ABBREVIATIONS:
        return False
    if re.match(r"^(?:[a-z]\.)*[a-z]$", word):
        return False
    return True


def split_sentences(text: str) -> list[str]:
    """Split plain paragraphs into sentences without breaking decimals or abbreviations."""
    result: list[str] = []
    for paragraph in re.split(r"\n{2,}", text):
        start = 0
        for match in _SENTENCE_END_RE.finditer(paragraph):
            marks = match.group(1)
            end = match.end()
            if marks == "." and not _closes_sentence(paragraph[: match.start()], paragraph[end:]):
                continue
            sentence = paragraph[start:end].strip()
            if sentence:
                result.append(sentence)
            start = end
        rest = paragraph[start:].strip()
        if rest:
            result.append(rest)
    return result


def _split_long_sentence(sentence: str, max_chars: int) -> list[str]:
    if len(sentence) <= max_chars:
        return [sentence]
    pieces: list[str] = []
    rest = sentence
    while len(rest) > max_chars:
        window = rest[:max_chars]
        clause = max(
            window.rfind(", "),
            window.rfind("; "),
            window.rfind(": "),
            window.rfind(" — "),
        )
        space = window.rfind(" ")
        if clause > max_chars / 3:
            cut = clause + 1
        elif space > 0:
            cut = space
        else:
            cut = max_chars
        piece = rest[:cut].strip()
        if piece:
            pieces.append(piece)
        rest = rest[cut:].strip()
    if rest:
        pieces.append(rest)
    return pieces


def baseline_tts_chunks(
    markdown: str,
    max_chars: int = DEFAULT_TTS_MAX_CHARS,
    target_chars: int = DEFAULT_TTS_TARGET_CHARS,
) -> list[str]:
    """Baseline TTS chunker matching Lattice's `speechChunks` contract."""
    pieces: list[str] = []
    for sentence in split_sentences(speakable_text(markdown)):
        pieces.extend(_split_long_sentence(sentence, max_chars))

    chunks: list[str] = []
    for piece in pieces:
        last = chunks[-1] if len(chunks) >= 2 else None
        if last is not None and len(last) + len(piece) + 1 <= target_chars:
            chunks[-1] = f"{last} {piece}"
        else:
            chunks.append(piece)
    return chunks


# ---------------------------------------------------------------------------
# TTS chunking grader
# ---------------------------------------------------------------------------

def grade_tts_chunks(case: Mapping[str, Any], chunks: Sequence[str]) -> dict[str, Any]:
    """Grade a list of TTS chunks against integrity, cleanliness, and prose coverage rules."""
    chunk_list = [str(c) for c in chunks]
    max_chars = int(case.get("max_chunk_chars", DEFAULT_TTS_MAX_CHARS))
    expect_empty = bool(case.get("expect_empty", False))
    expected_prose: list[str] = list(case.get("expected_prose_phrases", []))
    protected_tokens: list[str] = list(case.get("protected_tokens", []))
    forbidden_items: list[str] = list(case.get("forbidden_in_chunks", []))

    empty_indices = [i for i, chunk in enumerate(chunk_list) if not chunk.strip()]
    oversized = [
        {"index": i, "length": len(chunk), "max": max_chars}
        for i, chunk in enumerate(chunk_list)
        if len(chunk) > max_chars
    ]

    norm_chunks = [normalize_space(chunk).lower() for chunk in chunk_list]
    joined_norm = normalize_space(" ".join(chunk_list)).lower()

    broken_protected: list[str] = []
    for token in protected_tokens:
        needle = normalize_space(token).lower()
        if not any(needle in nc for nc in norm_chunks):
            broken_protected.append(token)

    broken_decimals: list[dict[str, Any]] = []
    broken_abbreviations: list[dict[str, Any]] = []
    for i in range(len(chunk_list) - 1):
        left = chunk_list[i].rstrip()
        right = chunk_list[i + 1].lstrip()
        if _TRAILING_DECIMAL_RE.search(left) and _LEADING_DIGIT_RE.search(right):
            broken_decimals.append({"left_index": i, "left_tail": left[-12:], "right_head": right[:12]})
        if _NON_TERMINAL_ABBREV_RE.search(left):
            broken_abbreviations.append({"left_index": i, "left_tail": left[-16:], "right_head": right[:16]})
        elif _NUMBER_ABBREV_RE.search(left) and _LEADING_DIGIT_RE.search(right):
            broken_abbreviations.append({"left_index": i, "left_tail": left[-16:], "right_head": right[:16]})
        elif _CONTEXT_ABBREV_RE.search(left) and right and right[0].islower():
            broken_abbreviations.append({"left_index": i, "left_tail": left[-16:], "right_head": right[:16]})

    leaked_syntax: list[str] = []
    for item in forbidden_items:
        needle = item.lower()
        if any(needle in chunk.lower() for chunk in chunk_list):
            leaked_syntax.append(f"forbidden:{item}")

    for chunk in chunk_list:
        for leak_name, pattern in _GENERIC_SYNTAX_LEAKS:
            if pattern.search(chunk):
                tag = f"pattern:{leak_name}"
                if tag not in leaked_syntax:
                    leaked_syntax.append(tag)

    matched_prose: list[str] = []
    missing_prose: list[str] = []
    if expected_prose:
        for phrase in expected_prose:
            if normalize_space(phrase).lower() in joined_norm:
                matched_prose.append(phrase)
            else:
                missing_prose.append(phrase)
        prose_coverage = len(matched_prose) / len(expected_prose)
    else:
        prose_coverage = 1.0

    failures: list[str] = []
    if expect_empty:
        if chunk_list:
            failures.append("expected_empty_chunks")
    else:
        if not chunk_list:
            failures.append("no_chunks_produced")
        if empty_indices:
            failures.append("empty_chunks_present")
        if oversized:
            failures.append("oversized_chunks")
        if broken_protected:
            failures.append("broken_protected_tokens")
        if broken_decimals:
            failures.append("broken_decimals")
        if broken_abbreviations:
            failures.append("broken_abbreviations")
        if leaked_syntax:
            failures.append("leaked_markdown_or_citation_syntax")
        if prose_coverage < 1.0:
            failures.append("dropped_prose")

    return {
        "case_id": case["id"],
        "category": case["category"],
        "passed": len(failures) == 0,
        "failures": failures,
        "chunk_count": len(chunk_list),
        "empty_chunk_indices": empty_indices,
        "oversized_chunks": oversized,
        "broken_protected_tokens": broken_protected,
        "broken_decimals": broken_decimals,
        "broken_abbreviations": broken_abbreviations,
        "leaked_syntax": leaked_syntax,
        "prose_coverage": round(prose_coverage, 4),
        "missing_prose": missing_prose,
    }


# ---------------------------------------------------------------------------
# Dataset loading, validation, summarization, and CLI
# ---------------------------------------------------------------------------

def load_dataset(path: Path | str = DEFAULT_DATASET) -> dict[str, Any]:
    """Load the voice evaluation dataset JSON file as UTF-8."""
    return json.loads(Path(path).read_text(encoding="utf-8"))


def validate_dataset(path_or_data: Path | str | dict[str, Any]) -> list[str]:
    """Validate schema, ID uniqueness, term grounding, and TTS fixture consistency."""
    if isinstance(path_or_data, (Path, str)):
        data = load_dataset(path_or_data)
    else:
        data = path_or_data

    problems: list[str] = []
    if not isinstance(data, dict):
        return ["dataset root must be a JSON object"]
    if data.get("schema") != SCHEMA_ID:
        problems.append(f"expected schema {SCHEMA_ID!r}, got {data.get('schema')!r}")

    stt_cases = data.get("stt_cases")
    if not isinstance(stt_cases, list) or not stt_cases:
        problems.append("stt_cases must be a non-empty list")
        stt_cases = []

    tts_cases = data.get("tts_chunking_cases")
    if not isinstance(tts_cases, list) or not tts_cases:
        problems.append("tts_chunking_cases must be a non-empty list")
        tts_cases = []

    seen_stt_ids: set[str] = set()
    for idx, case in enumerate(stt_cases):
        if not isinstance(case, dict):
            problems.append(f"stt_cases[{idx}] must be an object")
            continue
        cid = case.get("id")
        label = cid if isinstance(cid, str) and cid else f"stt_cases[{idx}]"
        for key in ("id", "category", "reference", "technical_terms"):
            if key not in case:
                problems.append(f"{label}: missing required key {key!r}")
        if not isinstance(cid, str) or not cid.strip():
            problems.append(f"{label}: id must be non-empty")
        elif cid in seen_stt_ids:
            problems.append(f"{label}: duplicate stt case id")
        else:
            seen_stt_ids.add(cid)

        if case.get("category") not in VALID_STT_CATEGORIES:
            problems.append(f"{label}: unknown stt category {case.get('category')!r}")

        reference = case.get("reference")
        if not isinstance(reference, str) or not reference.strip():
            problems.append(f"{label}: reference must be a non-empty string")
            continue

        terms = case.get("technical_terms")
        if not isinstance(terms, list) or not terms or not all(
            isinstance(t, str) and t.strip() for t in terms
        ):
            problems.append(f"{label}: technical_terms must be a non-empty list of strings")
            continue

        for term in terms:
            if technical_term_recall([term], reference)["recall"] < 1.0:
                problems.append(f"{label}: technical term {term!r} not found in reference")

        equivalents = case.get("equivalents")
        if equivalents is not None:
            if not isinstance(equivalents, dict):
                problems.append(f"{label}: equivalents must be an object mapping term -> list[str]")
            else:
                for eq_key, eq_vals in equivalents.items():
                    if eq_key not in terms:
                        problems.append(f"{label}: equivalent key {eq_key!r} not in technical_terms")
                    if not isinstance(eq_vals, list) or not all(
                        isinstance(v, str) and v.strip() for v in eq_vals
                    ):
                        problems.append(f"{label}: equivalents[{eq_key!r}] must be list of strings")

    seen_tts_ids: set[str] = set()
    for idx, case in enumerate(tts_cases):
        if not isinstance(case, dict):
            problems.append(f"tts_chunking_cases[{idx}] must be an object")
            continue
        cid = case.get("id")
        label = cid if isinstance(cid, str) and cid else f"tts_chunking_cases[{idx}]"
        required = (
            "id",
            "category",
            "markdown",
            "max_chunk_chars",
            "expected_prose_phrases",
            "protected_tokens",
            "forbidden_in_chunks",
            "expect_empty",
        )
        missing = [k for k in required if k not in case]
        if missing:
            problems.append(f"{label}: missing required keys {missing}")
            continue
        if not isinstance(cid, str) or not cid.strip():
            problems.append(f"{label}: id must be non-empty")
        elif cid in seen_tts_ids:
            problems.append(f"{label}: duplicate tts case id")
        else:
            seen_tts_ids.add(cid)

        if case["category"] not in VALID_TTS_CATEGORIES:
            problems.append(f"{label}: unknown tts category {case['category']!r}")

        markdown = case["markdown"]
        if not isinstance(markdown, str) or not markdown.strip():
            problems.append(f"{label}: markdown must be a non-empty string")
            continue

        max_chars = case["max_chunk_chars"]
        if not isinstance(max_chars, int) or max_chars <= 0:
            problems.append(f"{label}: max_chunk_chars must be a positive integer")

        expect_empty = case["expect_empty"]
        if not isinstance(expect_empty, bool):
            problems.append(f"{label}: expect_empty must be a boolean")
            continue

        if not expect_empty and not case["expected_prose_phrases"]:
            problems.append(f"{label}: non-empty tts case must define expected_prose_phrases")

        md_lower = markdown.lower()
        for token in case["protected_tokens"]:
            if token.lower() not in md_lower:
                problems.append(f"{label}: protected_token {token!r} missing from markdown")
        for forbidden in case["forbidden_in_chunks"]:
            if forbidden.lower() not in md_lower:
                problems.append(f"{label}: forbidden_in_chunks {forbidden!r} missing from markdown")

    return problems


def _mean(values: Sequence[float]) -> float:
    return round(sum(values) / len(values), 4) if values else 0.0


def summarize_stt_grades(grades: Sequence[Mapping[str, Any]]) -> dict[str, Any]:
    """Aggregate STT grade records."""
    by_category: dict[str, dict[str, Any]] = {}
    for cat in sorted({str(g["category"]) for g in grades}):
        items = [g for g in grades if g["category"] == cat]
        by_category[cat] = {
            "total": len(items),
            "passed": sum(1 for g in items if g["passed"]),
            "mean_wer": _mean([float(g["wer"]) for g in items]),
            "mean_cer": _mean([float(g["cer"]) for g in items]),
            "mean_term_recall": _mean([float(g["term_recall"]) for g in items]),
        }
    return {
        "mode": "stt",
        "total": len(grades),
        "passed": sum(1 for g in grades if g["passed"]),
        "pass_rate": _mean([1.0 if g["passed"] else 0.0 for g in grades]),
        "mean_wer": _mean([float(g["wer"]) for g in grades]),
        "mean_cer": _mean([float(g["cer"]) for g in grades]),
        "mean_term_recall": _mean([float(g["term_recall"]) for g in grades]),
        "by_category": by_category,
    }


def summarize_tts_grades(grades: Sequence[Mapping[str, Any]]) -> dict[str, Any]:
    """Aggregate TTS chunking grade records."""
    by_category: dict[str, dict[str, Any]] = {}
    for cat in sorted({str(g["category"]) for g in grades}):
        items = [g for g in grades if g["category"] == cat]
        by_category[cat] = {
            "total": len(items),
            "passed": sum(1 for g in items if g["passed"]),
            "mean_prose_coverage": _mean([float(g["prose_coverage"]) for g in items]),
        }
    return {
        "mode": "tts",
        "total": len(grades),
        "passed": sum(1 for g in grades if g["passed"]),
        "pass_rate": _mean([1.0 if g["passed"] else 0.0 for g in grades]),
        "mean_prose_coverage": _mean([float(g["prose_coverage"]) for g in grades]),
        "cases_with_broken_decimals": sum(1 for g in grades if g["broken_decimals"]),
        "cases_with_broken_abbreviations": sum(1 for g in grades if g["broken_abbreviations"]),
        "cases_with_leaked_syntax": sum(1 for g in grades if g["leaked_syntax"]),
        "cases_with_oversized_chunks": sum(1 for g in grades if g["oversized_chunks"]),
        "by_category": by_category,
    }


def load_jsonl(path: Path | str) -> list[dict[str, Any]]:
    """Read non-empty JSON lines from a UTF-8 JSONL file."""
    return eval_common.load_jsonl_records(path)


def grade_stt_jsonl(
    results_path: Path | str,
    dataset_path: Path | str = DEFAULT_DATASET,
) -> dict[str, Any]:
    """Grade STT JSONL rows (`{"case_id": "...", "transcript": "..."}`)."""
    dataset = load_dataset(dataset_path)
    expected_ids = [c["id"] for c in dataset["stt_cases"]]
    cases_by_id = {c["id"]: c for c in dataset["stt_cases"]}
    rows = load_jsonl(results_path)
    aligned = eval_common.align_results_by_id(
        rows, expected_ids, id_keys=("case_id", "id"), label="case_id"
    )
    grades: list[dict[str, Any]] = []
    for cid in expected_ids:
        row = aligned[cid]
        transcript = str(row.get("transcript") if "transcript" in row else row.get("hypothesis", ""))
        grades.append(grade_stt(cases_by_id[cid], transcript))
    return {
        "schema": SCHEMA_ID,
        "mode": "stt",
        "dataset": str(dataset_path),
        "summary": summarize_stt_grades(grades),
        "grades": grades,
    }


def grade_tts_jsonl(
    results_path: Path | str,
    dataset_path: Path | str = DEFAULT_DATASET,
) -> dict[str, Any]:
    """Grade TTS JSONL rows (`{"case_id": "...", "chunks": ["..."]}`)."""
    dataset = load_dataset(dataset_path)
    expected_ids = [c["id"] for c in dataset["tts_chunking_cases"]]
    cases_by_id = {c["id"]: c for c in dataset["tts_chunking_cases"]}
    rows = load_jsonl(results_path)
    aligned = eval_common.align_results_by_id(
        rows, expected_ids, id_keys=("case_id", "id"), label="case_id"
    )
    grades: list[dict[str, Any]] = []
    for cid in expected_ids:
        row = aligned[cid]
        chunks = row.get("chunks")
        if not isinstance(chunks, list):
            raise ValueError(f"TTS row {cid!r} must include a 'chunks' list")
        grades.append(grade_tts_chunks(cases_by_id[cid], chunks))
    return {
        "schema": SCHEMA_ID,
        "mode": "tts",
        "dataset": str(dataset_path),
        "summary": summarize_tts_grades(grades),
        "grades": grades,
    }


def _cmd_validate(args: argparse.Namespace) -> int:
    problems = validate_dataset(args.dataset)
    if problems:
        for item in problems:
            print(f"ERROR: {item}", file=sys.stderr)
        return 1
    data = load_dataset(args.dataset)
    print(
        f"OK: {len(data['stt_cases'])} STT cases and "
        f"{len(data['tts_chunking_cases'])} TTS chunking cases validated in {args.dataset}"
    )
    return 0


def _cmd_grade_stt(args: argparse.Namespace) -> int:
    report = grade_stt_jsonl(args.results, args.dataset)
    rendered = json.dumps(report, indent=2, ensure_ascii=False)
    if args.out:
        Path(args.out).write_text(rendered + "\n", encoding="utf-8")
    else:
        print(rendered)
    return 0


def _cmd_grade_tts(args: argparse.Namespace) -> int:
    report = grade_tts_jsonl(args.results, args.dataset)
    rendered = json.dumps(report, indent=2, ensure_ascii=False)
    if args.out:
        Path(args.out).write_text(rendered + "\n", encoding="utf-8")
    else:
        print(rendered)
    return 0


def _cmd_summary(args: argparse.Namespace) -> int:
    report = json.loads(Path(args.report).read_text(encoding="utf-8-sig"))
    mode = report.get("mode")
    grades = report.get("grades")
    if mode not in {"stt", "tts"} or not isinstance(grades, list):
        raise ValueError("Report JSON must include 'mode' ('stt' or 'tts') and 'grades'")
    dataset = load_dataset(args.dataset)
    if mode == "stt":
        expected_ids = [c["id"] for c in dataset["stt_cases"]]
        verified = eval_common.align_report_rows(
            grades, expected_ids, id_keys=("case_id", "id"), label="case_id"
        )
        summary = summarize_stt_grades(verified)
    else:
        expected_ids = [c["id"] for c in dataset["tts_chunking_cases"]]
        verified = eval_common.align_report_rows(
            grades, expected_ids, id_keys=("case_id", "id"), label="case_id"
        )
        summary = summarize_tts_grades(verified)
    print(json.dumps(summary, indent=2, ensure_ascii=False))
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Lattice voice pipeline (STT WER & TTS chunking) eval harness.")
    sub = parser.add_subparsers(dest="command", required=True)

    p_val = sub.add_parser("validate", help="Validate voice evaluation dataset.")
    p_val.add_argument("--dataset", default=str(DEFAULT_DATASET), help="Path to voice cases JSON.")
    p_val.set_defaults(func=_cmd_validate)

    p_stt = sub.add_parser("grade-stt", help="Grade Whisper STT transcripts JSONL.")
    p_stt.add_argument("results", help="Path to STT results JSONL.")
    p_stt.add_argument("--dataset", default=str(DEFAULT_DATASET), help="Path to voice cases JSON.")
    p_stt.add_argument("--out", help="Optional output path for graded JSON report.")
    p_stt.set_defaults(func=_cmd_grade_stt)

    p_tts = sub.add_parser("grade-tts", help="Grade TTS chunk outputs JSONL.")
    p_tts.add_argument("results", help="Path to TTS results JSONL.")
    p_tts.add_argument("--dataset", default=str(DEFAULT_DATASET), help="Path to voice cases JSON.")
    p_tts.add_argument("--out", help="Optional output path for graded JSON report.")
    p_tts.set_defaults(func=_cmd_grade_tts)

    p_sum = sub.add_parser("summary", help="Print aggregate summary from a graded report JSON.")
    p_sum.add_argument("report", help="Path to graded report JSON.")
    p_sum.add_argument("--dataset", default=str(DEFAULT_DATASET), help="Path to voice cases JSON.")
    p_sum.set_defaults(func=_cmd_summary)

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
