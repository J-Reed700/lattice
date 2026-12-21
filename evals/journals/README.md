# Journal Synthesis & Brief Evals

Offline dataset and deterministic grader for evaluating multi-week journal synthesis briefs against Lattice's map-merge-brief pipeline (`crates/lattice-desktop/tests/prompt-snapshots/journal-{map,merge,brief}.txt` and `crates/lattice-desktop/src/features/daily_notes/`).

## Files

| File | Purpose |
|---|---|
| `entries-v1.json` | Three multi-week synthetic journal arcs (46 dated entries total) and 18 graded cases covering weekly briefs, decision timelines, open vs. resolved blockers, superseded-plan checks, resolved audits, and abstention. |
| `../../scripts/journal_eval.py` | Standard-library dataset validator, deterministic brief grader, and CLI (`validate`, `grade`, `summary`). |
| `../../scripts/test_journal_eval.py` | Unit tests covering dataset validation, all grading dimensions, malformed-fixture rejection, and CLI workflows. |

## Dataset Design (`entries-v1.json`)

All arcs use invented projects, vendors, ticket IDs, and measurements so answers depend strictly on the journal entries rather than parametric memory:

- **`arc-meridian-migration`** (16 entries, `2026-03-02`–`2026-03-23`): Search indexing queue migration that reverses from Kafka (`$14,000`, `2026-03-20` cutover, `14-day` retention) to NATS JetStream (`$9,200`, `2026-03-30` cutover, `30-day` retention) while resolving TLS rotation and leaving two active blockers (`webhook-relay` `4 MiB` timeout and `us-east-1` VPC peering approval).
- **`arc-cedar-clinic-launch`** (15 entries, `2026-04-01`–`2026-04-21`): Outpatient clinic launch that switches from `OpenChart Cloud` (`$2,400/month` add-on, `2026-05-01` target, paper intake) to `MedBridge Local` (`$1,150/month`, `2026-05-11` target, `6 iPads` on VLAN `10.42.8.0/24`) while resolving fire-marshal and HVAC blockers and leaving two open blockers (`ColdChain Labs` NIST certificate and Dr. Elena Vasquez Medicaid credentialing).
- **`arc-kestrel-field-study`** (15 entries, `2026-05-04`–`2026-05-25`): Coastal glider deployment that switches from `R/V Cormorant`, `Pack-B` (`42 Ah`), `10-day` duration, hourly telemetry, and `600m` depth to `R/V Osprey` (`$3,600/day`), `Pack-D` (`78 Ah`), `18-day` duration, `4 hours` telemetry, and `550m` depth while leaving two open pre-deployment items (`filing #MB-2026-071` and a `24-hour` optode wet-conditioning soak).

## Validation Guarantees

`scripts/journal_eval.py validate` checks:

- Valid JSON schema (`schema_version == 1`), unique arc/entry/case IDs, and valid categories.
- Valid ISO-8601 dates (`YYYY-MM-DD`) strictly ascending and unique per arc.
- Every `expected_fact`, `superseded_fact`, and `expected_date` is anchored in its arc's entries.
- No `forbidden_claim` appears anywhere in its arc's entries.

## Grading Dimensions

`grade_brief(case, output_text, arc=None)` scores five deterministic dimensions:

1. **Fact recall** (`fact_recall`): Share of `expected_facts` present in the brief.
2. **Date fidelity** (`date_fidelity`): Recall of `expected_dates` multiplied by date precision against ISO dates not present in the arc.
3. **Superseded-state handling** (`superseded_score`, `stale_regressions`): Flags any `superseded_fact` stated in a sentence or bullet without a reversal/historical/resolution cue (e.g., `dropped`, `switched from`, `originally`, `resolved`, `->`). Acknowledging a superseded plan with an explicit reversal cue is not penalized.
4. **Forbidden-claim / hallucination rate** (`hallucination_rate`, `forbidden_hits`): Share of ungrounded `forbidden_claims` asserted in the output.
5. **Abstention accuracy** (`abstention_passed`): On `expect_abstention: true` cases, requires an explicit abstention cue (including Lattice's `None identified.`) with zero forbidden hits or fabricated dates; on answerable cases, allows section-level `None identified.` markers while failing total refusals.

## Usage

```bash
python3 scripts/journal_eval.py validate
python3 scripts/journal_eval.py grade path/to/results.jsonl --out graded.json
python3 scripts/journal_eval.py summary path/to/results.jsonl
python3 -m unittest discover -s scripts -p 'test_journal_eval.py'
```

Each line of `results.jsonl` should be a JSON object with `case_id` and `output` (or `brief`):

```json
{"case_id": "meridian-weekly-brief", "output": "## Executive Summary\n..."}
```
