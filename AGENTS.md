# Lattice Agent Guidelines

## Engineering Principles: No Arbitrary Limits (Strict)

- **Never introduce arbitrary numerical limits or caps** (e.g., capping indexed files at 20,000, artificial item/file/row count ceilings, or magic-number truncation cutoffs) unless backed by a **concrete, documented physical, security, or external-protocol reason** (such as untrusted archive/zip-bomb decompression guards, OOM protection against loading a single multi-gigabyte blob into an in-memory editor string, external API/SQLite parameter limits, or model context-window token capacity).
- When data or workloads grow large (repositories with 100k+ files, large corpora, long histories), **scale via streaming, batching, incremental stamps, pagination, cancellation, or background turn-yielding** — never by capping or refusing user data at an arbitrary number.
- Any bound that *is* justified by a physical, security, or protocol constraint must explicitly document in code **why** that bound exists and what constraint dictates it.

## Local Verification & Fast Feedback Loop

Do **not** run the entire workspace test suite (14,000+ Rust tests, 900+ Vitest files, or full Playwright specs) locally on every change — that takes hours and blocks iteration. Leave the full matrix to CI unless the user explicitly asks for a full local sweep.

By default, verify changes locally in **2–5 minutes** using fast static gates plus **targeted tests for touched modules only**:

1. **Fast static & contract gates** (run only what applies to touched layers, sequentially):
   - TypeScript / Lint: `npm run type-check`, `npm run type-check:e2e`, `npm run lint`
   - Contracts & SQL: `npm run contracts:check`, `npm run contracts:commands`, `npm run contracts:sql`, `npm run test:sql`
   - Rust bindings & boundaries (when Rust changed): `RUST_MIN_STACK=16777216 CARGO_BUILD_JOBS=2 npm run bindings:check` and `RUST_MIN_STACK=16777216 bash scripts/check-rust-layer-boundaries.sh`
   - Frontend bundle budget (when frontend changed): `npx vite build && node scripts/check-initial-js-budget.mjs dist`
2. **Targeted frontend tests:**
   - `npx vitest run <touched test files or directories> --maxWorkers=2`
   - Or `npx vitest run --changed --maxWorkers=2`
3. **Targeted Rust tests:**
   - `cd crates/lattice-desktop && RUST_MIN_STACK=16777216 CARGO_BUILD_JOBS=2 cargo test --locked -p <touched-crate> <module::filter> -j 2 -- --test-threads=2`
   - Standalone `lattice-sync` (when `crates/lattice-sync/` changed): `RUST_MIN_STACK=16777216 CARGO_BUILD_JOBS=2 cargo test --manifest-path crates/lattice-sync/Cargo.toml -j 2 -- --test-threads=2`
4. **Targeted Playwright E2E** (only when touching UI/routes/smoke-tested flows):
   - `npx playwright test <spec-file> -g "<specific test>" --project=web-smoke --workers=1`

## Hardware & Concurrency Safety (Strict)

- **Never run builds or test suites concurrently across multiple agents/workers.** Parallel `cargo`, `vitest`, or `playwright` runs can take down the MacBook.
- Serialize all build, compile, type-check, and test commands through **one runner, strictly one command at a time**, with capped concurrency:
  - Cargo: `RUST_MIN_STACK=16777216 CARGO_BUILD_JOBS=2` and `-j 2 -- --test-threads=2`
  - Vitest: `--maxWorkers=2`
  - Playwright: `--workers=1`
- In multi-agent / swarm workflows, editing workers must do static inspection and edits only — leave all builds/tests to the single designated verifier.
- When running commands inside a git worktree, reuse the main workspace's `CARGO_TARGET_DIR` and `node_modules` rather than compiling or installing from scratch.

## Build & Environment Guardrails

- Do **not** run `npm run build` for frontend verification (it triggers the full desktop Tauri bundle via `scripts/build/build-auto.js`). Use `npx vite build` instead.
- Never statically import `@/lib/bindings` into the initial entry bundle chain (keep initial route JS within `scripts/check-initial-js-budget.mjs`).
- Never touch the live user database (`~/Library/Application Support/tech.lattice.app/lattice.db`), never start `lattice-desktop` or `llama-server` without explicit go-ahead, and never kill `tauri:dev` or `rust-analyzer`.
- Never print, stage, or commit secrets or local scratch files (`.env`, `.tmp-pr/`, `artifacts/`).

## Review & Git Hygiene

- Review all changes adversarially (challenge edge cases, contract boundaries, backwards compatibility, and error paths) before landing.
- Commit strictly as the repository owner (`J-Reed700 <57416645+J-Reed700@users.noreply.github.com>`) with zero AI/assistant `Co-authored-by` trailers, and push to remotes only when explicitly requested.
