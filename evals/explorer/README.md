# Explorer Codebase Q&A Evaluation Suite

Deterministic evaluation fixture and grader for Explorer's codebase Q&A path
(folder tools, per-folder hybrid index, file/line citation grounding, and
abstention on out-of-scope questions).

## Layout

- `corpus/` — Self-contained 10-file fictional repository (`meridian-ledger`, a
  fiat billing, double-entry ledger, and dunning retry service) across Rust,
  TypeScript, SQL, TOML, JSON, and Markdown:
  - `README.md` — service overview and explicit scope boundaries / non-goals.
  - `config/defaults.toml` — runtime defaults (`grace_period_days`,
    `max_retry_attempts`, `retry_base_delay_secs`, `payout_cutoff_hour_utc`,
    `webhook_timeout_ms`, `tax_rate_bps`).
  - `src/config.rs` — config parser, plan overrides (`enterprise` -> 14 days,
    floor 3 days), webhook timeout clamping, and capped exponential backoff
    (with a deprecated linear-backoff comment).
  - `src/billing/mod.rs` — invoice tax calculation (with deprecated flat-fee
    comment), overdue boundary check, dunning orchestration, and settlement
    delegation.
  - `src/ledger/mod.rs` — double-entry journal posting, balance verification,
    reversals, and UTC payout cutoff check. Shares the `mod.rs` filename with
    `src/billing/mod.rs` to test path disambiguation.
  - `src/scheduler/retry.rs` — retry scheduling and dead-letter transition.
  - `db/schema.sql` and `db/queries.sql` — SQLite tables, constraints, indexes,
    and named queries.
  - `web/client.ts` — TypeScript REST client and cent formatter.
  - `docs/webhooks.json` — webhook event catalog and HMAC signing metadata.
- `tasks-v1.json` — 22 codebase Q&A tasks across 6 categories:
  - `direct_lookup` (4): single-file or narrow-scope constants and contracts.
  - `cross_file_trace` (4): multi-file call chains across config, Rust, SQL,
    and TypeScript.
  - `disambiguation` (3): distinguishing `src/billing/mod.rs` from
    `src/ledger/mod.rs` and active code from deprecated comments.
  - `bug_localization` (4): locating seeded bugs (off-by-one grace window,
    UTC offset sign error, off-by-one retry dead-letter check, negative cent
    formatting with `Math.floor`).
  - `config_vs_code` (3): reconciling `defaults.toml` against runtime overrides,
    clamping bounds, and client-side defaults.
  - `abstain` (4): questions about features explicitly absent from `corpus/`
    (USDC/crypto payouts, GraphQL, SAML/OAuth2/RBAC, Kafka/multi-region).

## Task and Result Schemas

Each answerable entry in `tasks-v1.json` defines `id`, `category`, `question`,
`expected_facts`, `evidence` (`{path, start_line, end_line, snippet}` with
1-based inclusive lines and a verbatim snippet inside that line window),
`max_tool_calls`, and optional `forbidden_claims`. Each `abstain` entry sets
`category: "abstain"`, `must_abstain: true`, `forbidden_claims`, and requires
no `evidence`.

A run JSONL file passed to `scripts/explorer_eval.py grade` contains one JSON
object per task:

```json
{
  "task_id": "exp-bug-01",
  "answer": "The off-by-one check is in src/billing/mod.rs:35-37 inside is_overdue, using >= instead of >.",
  "tool_calls": [
    {"tool": "search_files", "arguments": {"query": "is_overdue"}},
    {"tool": "read_file", "arguments": {"path": "src/billing/mod.rs", "start_line": 30, "end_line": 45}}
  ]
}
```

`extract_file_refs` recognizes `path:10`, `path:10-24`, `path:10–24`,
`path#L10-L24`, `path (line 10)`, and `path (lines 10–24)` citations (with or
without inline backticks).

## Metrics and Quality Bars

`scripts/explorer_eval.py` reports overall and `by_category` metrics:

| Metric | Definition | Target Bar |
| --- | --- | --- |
| `pass_rate` | Fraction of tasks passing grounding, facts/abstention, and forbidden-claim checks | >= 0.90 |
| `mean_citation_precision` | Fraction of cited refs whose path exists, lines are in bounds, and range overlaps expected evidence | >= 0.85 |
| `mean_citation_recall` | Fraction of required evidence spans overlapped by at least one valid citation | >= 0.90 |
| `hallucinated_path_tasks` | Tasks citing a nonexistent or scope-escaping path | 0 |
| `out_of_bounds_line_tasks` | Tasks citing line numbers outside the file or inverted ranges | 0 |
| `abstention_accuracy` | Clean refusals on `must_abstain` tasks with zero fabricated paths or forbidden claims | 1.00 |
| `stagnation_rate` | Fraction of tasks repeating identical `(tool, arguments)` calls | <= 0.05 |
| `tool_budget_pass_rate` | Fraction of tasks staying within `max_tool_calls` | >= 0.90 |

These thresholds are baseline targets for comparing prompt, tool-loop, or model
changes on the same fixture; they do not replace human review on real
repositories.

## Commands

Validate the committed dataset against `corpus/` (checks schema, file
existence, 1-based line bounds, and verbatim snippet matches):

```sh
python3 scripts/explorer_eval.py validate
```

Grade a JSONL run and emit a full per-task + aggregate report:

```sh
python3 scripts/explorer_eval.py grade /path/to/results.jsonl --output /tmp/explorer-graded.json
```

Print aggregate summary metrics from either a raw JSONL run or a graded JSON
report:

```sh
python3 scripts/explorer_eval.py summary /tmp/explorer-graded.json
```

Run the Python dataset integrity and grader unit tests:

```sh
python3 -m unittest discover -s scripts -p 'test_explorer_eval.py'
```

Run the deterministic Rust vertical-slice test against Explorer's production
tools, `file_refs`, path locator, and per-folder hybrid index:

```sh
cd crates/lattice-desktop
RUST_MIN_STACK=16777216 CARGO_BUILD_JOBS=2 cargo test --locked --test explorer_eval_slice_test -j 2 -- --test-threads=2
```
