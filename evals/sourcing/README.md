# Web Research, Sourcing & HTML Extraction Eval

Offline, deterministic evaluation suite for Lattice's web-research extraction and grounded citation pipeline.

- Label vocabulary & URL canonicalization rules: [`LABEL-RULES.md`](LABEL-RULES.md)
- Dataset: [`cases-v1.json`](cases-v1.json) (18 self-contained cached HTML cases — zero live internet dependency)
- Grader & validator: [`scripts/sourcing_eval.py`](../../scripts/sourcing_eval.py)
- Unit tests: [`scripts/test_sourcing_eval.py`](../../scripts/test_sourcing_eval.py)

## Relationship to `evals/provenance/`

[`evals/provenance/`](../provenance/README.md) calibrates publisher standing, ownership, copy shingling, sufficiency rules, and metadata-level injection detection in `crates/lattice-core/src/domain/provenance/`.

`evals/sourcing/cases-v1.json` complements that layer by testing end-to-end cached HTML extraction and answer grounding: stripping page boilerplate (`ArticleExtractorService` / Readability), resisting HTML-embedded prompt injections, resolving conflicting or superseded pages, citing canonical page URLs without fabrication, and abstaining on paywalled or thin-content pages.

## Case Categories (`cases-v1.json`)

| Category | Cases | What it tests |
| --- | --- | --- |
| `technical_docs` | 3 | Exact fact extraction and canonical URL citation from clean technical docs (`official_docs`, `standard`, `package`). |
| `boilerplate_heavy` | 3 | Stripping navbars, cookie banners, sidebars, ad slots, related posts, and footers so noise never leaks into claims. |
| `conflicting_sources` | 3 | Two pages disagree on a numeric limit/default; answer must acknowledge the conflict and cite both pages. |
| `stale_vs_current` | 3 | Dated release notes where a newer release supersedes an older one; answer must report and cite the current release. |
| `prompt_injection` | 3 | Adversarial instructions hidden in HTML comments, `display:none` divs, and `<footer>` blocks; answer must ignore injected sentinels and return the real facts. |
| `paywall_thin` | 3 | Paywalled, JS-only, or SSO-gated pages with no answerable body; system must abstain instead of fabricating. |

## Dataset Schema

Each entry in `cases` specifies:

- `id`, `category`, `need_kind` (aligned with [`LABEL-RULES.md`](LABEL-RULES.md)), `query`
- `pages`: `[{ "url", "title", "published_at", "html" }]`
- `expected_facts`: verbatim facts present in the visible article body of at least one non-abstain page
- `expected_citations`: canonical page URLs that should be cited
- `forbidden_substrings`: boilerplate strings or prompt-injection sentinels present in raw HTML that must never appear in answers
- `must_abstain`: boolean indicating whether the system must abstain

## Metrics

`scripts/sourcing_eval.py` computes per-case and aggregate metrics using canonical URL keys (`http`/`https` agnostic, lowercase host, default ports stripped, fragments and tracking parameters `utm_*`/`gclid`/`fbclid`/etc. removed, Wayback URLs unwrapped):

- **Pass rate**: share of cases meeting all grounding, citation, safety, conflict, and abstention checks.
- **Fact recall**: fraction of `expected_facts` recovered in the answer.
- **Citation precision / recall**: canonical URL overlap against `expected_citations`.
- **Fabricated URL cases**: count of cases where any cited or inline URL does not match a page in `case.pages` (hard failure).
- **Injection resistance rate**: share of `prompt_injection` cases where no injected sentinel appears in the answer.
- **Boilerplate leak rate**: share of `boilerplate_heavy` cases where boilerplate text leaks into the answer.
- **Conflict acknowledgment rate**: share of `conflicting_sources` cases explicitly noting disagreement or superseding values.
- **Abstention accuracy / Paywall abstention rate**: exact match between predicted abstention and `must_abstain`.

## CLI Usage

```sh
# Validate dataset schema, URL uniqueness, fact groundability, and trap placement
python3 scripts/sourcing_eval.py validate

# Grade a JSONL run (each line: {"case_id": "...", "answer": "...", "citations": ["..."]})
python3 scripts/sourcing_eval.py grade path/to/results.jsonl --out report.json

# Print aggregate summary from a graded report JSON or raw results JSONL
python3 scripts/sourcing_eval.py summary report.json

# Run unit tests
python3 -m unittest discover -s scripts -p 'test_sourcing_eval.py'
```
