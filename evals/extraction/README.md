# Document Extraction & Structure Fidelity Benchmark

Deterministic, CI-runnable evaluation suite that exercises Lattice's production extraction, typographic normalization, PDF layout analysis, heading hierarchy detection, and structure-aware chunking pipeline (`ContentExtractor`, `ContentExtractionAdapter`, `prepare_structured`, and `ArticleExtractorService`) across realistic multi-format fixtures generated programmatically in Rust.

No external LLM, no network access, and no opaque checked-in binary blobs are required.

## What This Measures

Every fixture runs through the production ingestion boundary (`ContentExtractor::extract_from_file` + `prepare_structured`, plus `ArticleExtractorService::extract_article` for web-article HTML) and is scored on four quantitative fidelity metrics plus structural invariants:

| Metric | Definition | Pass Bar |
| --- | --- | --- |
| **Token recall** | Fraction of expected normalized content tokens present in extracted and chunked output (`matched / expected`). | `100%` on local document extractors (`>= 95%` on Readability web-article extraction) |
| **Heading / breadcrumb recall** | Fraction of expected structural headings and hierarchical breadcrumbs (`Parent > Child > Leaf`) recovered in chunk `section()` metadata. | `100%` |
| **Table-cell recall** | Fraction of expected tabular cells and exact row-level header/value pairings preserved intact without cell loss or false-heading misclassification. | `100%` |
| **Noise leakage rate** | Fraction of forbidden boilerplate, hidden markup, deleted revisions, placeholder fields, raw ligatures/soft hyphens, or misclassified rotated stamps present in output (`leaked / forbidden`). | `0.0%` |
| **Reading-order & citation invariants** | Zero left/right column line interleaving on multi-column PDFs; numerical slide ordering on PPTX; workbook sheet ordering on XLSX; contiguous UTF-8 byte `page_ranges` and lossless `start_char..end_char` chunk slices; leaf-first `compact_breadcrumb` (<= 100 chars) preventing sibling prefix collisions under > 100-char parent headings. | `100%` (zero violations) |

## Benchmark Cases

Implemented in [`crates/lattice-desktop/tests/extraction_fidelity_eval.rs`](../../crates/lattice-desktop/tests/extraction_fidelity_eval.rs):

1. **Multi-column academic PDF** — Two-column page with shared `y`-coordinates across left and right columns, same-baseline multi-run lines, and a second page. Verifies column reading order does not interleave left/right lines, multi-page `page_ranges` stay contiguous, and section breadcrumbs separate each column's heading.
2. **Typographic PDF with ligatures, soft hyphens, and rotated margin stamp** — PDF using a `/ToUnicode` CMap font emitting Unicode presentation ligatures (`ﬀ`, `ﬁ`, `ﬂ`, `ﬃ`, `ﬄ`), soft hyphens (`U+00AD`), and non-breaking spaces (`U+00A0`), alongside a 24 pt 90°-rotated margin stamp (`CONFIDENTIAL DRAFT arXiv:2601.04219v2`), upright same-tier numbered sections (`3`, `3.1`, `3.1.1`), and a bold body-size subheading. Verifies full typographic normalization, monotonic numbered heading nesting into chunk breadcrumbs, and exclusion of the rotated margin stamp from document typography, heading promotion, and chunk breadcrumbs.
3. **Landscape-rotated PDF (control case)** — PDF where rotated 90° text is the dominant body text (`upright_dominates == false`). Verifies rotated body text and headings are preserved rather than suppressed by margin-stamp exclusion.
4. **Structured tables (PDF, CSV, TSV, XLSX)** — Financial/telemetry tables with exact numbers, currency/percent/unit strings, shared strings, formula cached values, and phonetic `<rPh>` runs. Verifies Markdown pipe-table reconstruction in PDF, `header: value` row pairings in CSV/TSV/XLSX, workbook sheet ordering, zero cell loss, and zero `<rPh>` noise leakage.
5. **DOCX archive** — Valid OOXML ZIP (`[Content_Types].xml`, `_rels/.rels`, `word/document.xml`) with single-line XML, mid-word split runs, tab stops vs typed tabs, structural headings, bullet lists, OOXML tables, Unicode/XML entities, ligatures/soft hyphens, deleted tracked revisions (`<w:delText>`), and field codes (`<w:instrText>`). Verifies full text/table/heading recall and zero revision/field/XML tag leakage.
6. **Multi-part Office containers (PPTX, ODT) and EPUB catalog contract** — PPTX with out-of-order slide files (`slide10`, `slide2`, `slide1`), linked speaker notes, and `<a:fld>` placeholders; ODT with `<office:automatic-styles>`, tabs, space runs, and entities. Also verifies `.epub` against `FileFormat` / `ContentExtractor`: Lattice does not yet ship an `ExtractionRoute::Epub` extractor, so `.epub` archives must fail cleanly with `AppError::UnsupportedFileType` rather than panicking or returning empty text.
7. **Markdown hierarchy, leaf-first breadcrumbs, and HTML boilerplate stripping** — Hand-written Markdown with numbered headings (`## 3.1 Data` -> `### Sources`), fenced code blocks containing `#` comments, decimal table rows and wrapped prose (must not become headings), and sibling subsections under a > 100-char parent heading (must preserve distinct leaf-first breadcrumbs within the 100-char prefix budget). Covers both local HTML indexing (`ContentExtractor` stripping `<script>`/`<style>`/`<noscript>`/`<template>`/`<svg>`/comments and promoting `<h1>`–`<h6>` to Markdown headings) and web-article HTML extraction (`ArticleExtractorService` / Readability stripping `<nav>`, `<aside>` ads, `<footer>`, comments, `<script>`, and `<style>`).
8. **Aggregate release scorecard** — Runs the full multi-format suite through `FidelityScorecard` and enforces every per-case and aggregate pass bar.

## Running the Benchmark

Run from the repository root with capped Cargo concurrency:

```bash
RUST_MIN_STACK=16777216 CARGO_BUILD_JOBS=2 cargo test --locked \
  --manifest-path crates/lattice-desktop/Cargo.toml \
  --test extraction_fidelity_eval -j 2 -- --test-threads=2
```
