# Contributing

Thanks for helping improve Lattice. Keep changes focused, include tests for
behavioral changes, and avoid committing local reports or work-session notes.

## Setup

On macOS or Linux, `./setup.sh --dev` installs the toolchains and
dependencies and starts the app in development mode (`setup.cmd` or
`setup.ps1 -Dev` on Windows). The README's
[Quickstart](README.md#quickstart) and
[Developer setup](README.md#developer-setup) sections list what it installs.

To do it by hand, install Node.js 20.19+ or 22.12+ (CI uses 24), rustup
(`rust-toolchain.toml` pins the Rust version, and rustup installs it on the
first build), and the platform prerequisites listed by Tauri. Then run:

```bash
npm ci
npm run dev
```

`npm run dev` and `npm run tauri:dev` run `scripts/ensure-sidecar.mjs` first,
which installs or updates the pinned `llama-server` sidecar automatically. To
pre-fetch or verify it manually, run
`bash crates/lattice-desktop/scripts/fetch-llama-binaries.sh`.

## Code organization

Keep the repository root for package manifests, tool configuration, and project
entry points. Put implementation and operational helpers in their owning folders:

| Location | Responsibility |
| --- | --- |
| `src/features/<feature>/` | React feature views, hooks, models, and API clients |
| `src/shared/` | Shared IPC transport and cross-feature primitives |
| `src/pages/` | Pages that combine features which cannot import each other |
| `src/components/` | Shared UI primitives and the app shell (`Layout`, `RootLayout`) |
| `crates/lattice-core/src/application/` | Cross-feature contracts, ports, and orchestration |
| `crates/lattice-core/src/domain/` | Business rules grouped into conversation, download, models, and shared entities/value objects |
| `crates/lattice-core/src/shared/` | Cross-cutting types, errors, IPC, filesystem, HTTP, persistence formatting, runtime, and resilience helpers |
| `crates/lattice-desktop/src/features/<feature>/` | Desktop capabilities, including their commands, loaders, services, and repositories |
| `crates/lattice-desktop/src/infrastructure/` | Shared technical implementations, grouped by responsibility |
| `crates/lattice-desktop/src/interfaces/` | Dependency injection and shared IPC adapters |
| `crates/lattice-desktop/src/bin/<tool>/` | Developer executables and their private helpers |
| `crates/lattice-desktop/src/desktop_e2e/` | Helpers compiled only into the instrumented desktop executable |
| `crates/lattice-desktop/migrations/` | SQLite migrations, one dated file per schema change |
| `crates/lattice-desktop/scripts/` | Sidecar, migration and SQLx-cache maintenance scripts |
| `crates/lattice-audio/src/` | On-device speech synthesis (Kokoro) and recognition (Whisper) engines on Candle |
| `crates/lattice-forge/src/` | GitHub and GitLab HTTPS adapters for Review |
| `crates/lattice-git/src/` | Pure-Rust read-only git and diff adapters (`gix`, `imara-diff`) |
| `crates/lattice-hub/src/` | Headless memory hub domain, authorization policy, ports, and use cases |
| `crates/lattice-index/src/` | SQLite FTS5 passage index and USearch HNSW vector index |
| `crates/lattice-indexing/src/` | Document indexing pipeline, content extractors, chunking, watched folders, library GC and vision OCR; no Tauri |
| `crates/lattice-learning/src/` | Learning Studio engine (curriculum, labs, practice, FSRS recall) |
| `crates/lattice-llm/src/` | LLM clients, scheduler and instance pool, `llama-server` sidecar management, embedding generation and model downloads; the commands and dependency wiring stay in the desktop crate |
| `crates/lattice-mcp/src/` | Stateless Streamable HTTP MCP transport, bearer auth, and origin/host guard for the memory hub |
| `crates/lattice-mcp-stdio/src/` | Standalone stdio-to-Streamable-HTTP bridge for the memory hub |
| `crates/lattice-store/src/` | Shared SQLite repositories and row mappers (documents, chunks, embeddings, file intents, mentions, watched files, workspace notes) |
| `crates/lattice-sync/src/` | Optional sync service, organized into HTTP, sync, and persistence modules |
| `scripts/` | Repository checks and evaluation runners |

Keep code with its owner: embedding loading belongs in
`crates/lattice-llm/src/embedding/`, LLM loading in `crates/lattice-llm/src/llm/`
and messaging in the desktop crate's `infrastructure/events/`. Indexing,
extraction and OCR belong in `lattice-indexing`, and SQL adapters that the
library crates use in `lattice-store`. The desktop's other cross-feature SQL
adapters stay in
`infrastructure/persistence/repositories/`.
Avoid adding loose implementation files to the crate or infrastructure roots.
`lib.rs`, `main.rs`, and each folder's `mod.rs` define entry points and module
surfaces. Move callers to the new module path when reorganizing code.

Use `domain/models/` for model catalogs, selection, metadata, and artifact rules;
`domain/conversation/` owns conversation aggregates and memory rules, and
`domain/download/` owns sessions and progress snapshots. Shared primitives live
in `shared/types/`, while technical helpers go in their named module (`fs`,
`http`, `runtime`, `resilience`, `encoding`, `persistence`, or `text`). Keep
application errors in `shared/error/` and IPC envelopes in `shared/ipc/`.
Do not recreate a generic `shared/utils/` folder or a second `Result` alias.
`domain/error.rs` and `shared/constants.rs` remain small, explicit module roots.

`npm run dev` runs the app in development mode (`tauri dev`), and
`npm run build` builds the desktop app and its installers (`tauri build`); pass
Tauri options after `--`, as in `npm run build -- --debug --no-bundle`. To build
only the web frontend, run `npx vite build`.
Run the base-schema smoke check with `bash crates/lattice-desktop/scripts/test-migrations.sh`.
OpenTelemetry OTLP trace export is excluded from default and release builds; opt
in locally with `--features otel` (see
`crates/lattice-desktop/src/infrastructure/observability/README.md`).

## Architecture conventions

Each feature repository is the source of truth for persisted feature state.
Code in domain and use-case layers should not inspect the filesystem or issue
raw SQL to decide whether state exists. Add a typed repository operation when
one is missing. Filesystem access is appropriate for user-selected imports and
artifact cleanup; exceptions to the automated check require an inline
`repository-barrier-allow` comment explaining why.

Only `src/shared/ipc/transport.ts` calls `invoke()`, and it accepts only a
command name from the generated `src/shared/ipc/routes.generated.ts`. Feature
clients in `src/features/<feature>/api/client.ts` wrap the commands;
`src/lib/api.ts` (`VaultAPI`) loads them on first use. Views
(`src/components/**`, `src/features/*/components/**`) reach the backend through
query and mutation hooks: lint rejects a value import of `VaultAPI`, a feature
client, the transport or a `@tauri-apps` plugin there. The files that predate
those rules are listed in `eslint.config.js`; lint fails once a listed file no
longer needs its entry, so the lists only shrink. Do not add to them. Keep
shared persisted queries and mutations with their feature; every mutation must
update or invalidate all relevant query keys. Stores and model helpers must not
import views. Features are listed in order in `FEATURE_LAYERS`
(`eslint.config.js`), and each may import only from features on earlier lines,
so they cannot come to depend on each other in a loop. List a new feature folder
there; lint fails until you do. `src/shared`, shared UI, stores and utilities
import no feature, and a page that combines two features lives in `src/pages`.

In the frontend, use React Query for state owned by the backend. Zustand is for
UI-only preferences such as panel state, sorting, and theme. Do not mirror
backend state in a client store or `localStorage`.

Keep one representation for each domain concept. Rust DTOs exported over IPC
come from the generated TypeScript bindings (`src/lib/bindings`); types in
`src/types/api` re-export them rather than redeclaring them.

In Rust, `bash scripts/check-rust-layer-boundaries.sh` enforces the inner
layers: `domain` imports no other layer and touches no filesystem or
environment, `application` imports no feature, infrastructure or interfaces
module, and `shared/error` imports no layer or driver. It also ratchets the
outer ring against `scripts/rust-architecture-check/baseline.txt`:
infrastructure importing a feature, one feature referencing another (except
the edges allowed, each with a reason, in
`scripts/rust-architecture-check/feature-graph.txt`), feature cycles, a
feature re-exporting `lattice_core` or another feature, the DI
`Container` imported outside plugin, command, DI, desktop, bootstrap and
interfaces files, the composition root (`bootstrap`, startup and shutdown)
referenced from anywhere but `main.rs`, `lib.rs` and `bin/*`, raw
`tokio`/`tauri`/`std::thread` spawns outside `shared/runtime`, global state
and file length. A new or rising count fails. After removing violations, run
`bash scripts/check-rust-layer-boundaries.sh --write-baseline` and commit the
smaller baselines; never add a line to get a change through. To find every
site of a rule, run
`bash scripts/check-rust-layer-boundaries.sh --list <rule> [subject]`.

The same check holds six data-access rules at zero, with no baseline. A
transaction begins only with `begin_write()` or `begin_read()` (SQLite crates;
the Postgres sync server keeps `.begin()`). Only a data module builds or runs
SQL: a `lattice-store` file, or a path segment or file stem that is
`repository`, `repositories`, `persistence`, `store`, `storage`, `database` or
`migrations`, or ends in `_repository` or `_store`. A function that runs two or
more statements, or is a unit of work, runs them in one transaction, and
awaits nothing under an open write unit but its own statements; a function
that must do otherwise is listed in `EXCEPTIONS` in
`scripts/rust-architecture-check/src/data_access.rs` with its reason. Only data
modules name sqlx, and they keep the driver's handles (pools, connections,
`sqlx_pool()`) inside them. Every statement runs in a unit of work, and a
statement that writes runs on a write unit: `begin_write()` waits its turn in
the database's write queue before it takes a connection, and a function that
writes takes `&mut WriteTx`. The check flags only SQL it can read; a read unit
that changed rows rolls them back and fails its commit, so a write the check
cannot see never lands off the queue. Only the openers (the `Database` in
`shared/persistence`, the live database's directory and the passage index's
store) create a pool or a `Database`; everything else takes the one it is given.

The check also holds `raw-process` at zero: production code starts a child
process only through `lattice_core::shared::process::BoundCommand`, which ends
the child with Lattice however Lattice ends, so naming `std::process::Command`
or `tokio::process::Command` anywhere else fails. A launch that must outlive
Lattice (revealing a file in the OS file manager) carries a
`// detached-process: <reason>` comment directly above the statement or its fn.

It holds `adapter-crate-import` at zero as well: only `crates/lattice-git` names
`gix` or `imara_diff`, only `crates/lattice-forge` may make forge HTTP calls
(naming `reqwest` in `features/git_review` or in core's `git_review` modules and
ports fails), and only `interfaces/di` names `lattice_git` or `lattice_forge`.
Everything else reaches git and the forges through the core ports.

Use the shared mechanisms instead of a feature-local copy:
`shared::runtime::background::spawn` for detached tasks (a deliberate raw
spawn needs a `// raw-spawn: <reason>` comment); a job kind on the shared job
runtime (`shared/runtime/jobs`, reported on `jobs://status`) for work that
must survive a restart or show progress; `LLMPort` with typed requests for
model calls, which the backend's scheduler admits; `grounded_generation` for
generators outside chat's tool loop; and `HybridSearchUseCase` for library
retrieval.

When adding a Tauri command, update all five integration points:

1. The `#[tauri::command]` implementation.
2. The feature's `tauri::generate_handler!` registration.
3. The command list in `crates/lattice-desktop/build.rs`.
4. The permission entry in `crates/lattice-desktop/capabilities/main.json`.
5. The command list in `crates/lattice-desktop/src/bin/export_bindings/main.rs`, then
   `npm run bindings:generate`, which also regenerates
   `src/shared/ipc/routes.generated.ts`.

Missing step 3 or 4 still compiles and is rejected at runtime;
`npm run contracts:commands` catches it. It also fails on a new
`#[tauri::command]` function that no handler registers
(`scripts/tauri-command-orphans.baseline`).

Schema changes go in a new dated migration,
`crates/lattice-desktop/migrations/YYYYMMDDHHMMSS_name.sql`. Never edit a migration that
has been applied, including the squashed `20260916000000_init_schema.sql`;
sqlx checksums applied migrations and startup refuses a changed history.
Lattice is pre-release, so don't add compatibility code for old local data.
Full workspace-note edits must include the revision read by the editor. Captures
append inside a repository transaction; do not implement read/modify/write of a
whole note in the renderer. A conflict must retain the draft and surface an error.

## Before opening a pull request

Run the checks relevant to your change. The CI workflow is the authoritative
list; the common local checks are:

For all test layers, use `npm run test:all` after installing the desktop test
prerequisites. It includes renderer coverage, all non-ignored Rust tests,
Chromium/WebKit journeys and the isolated packaged desktop suite. See the
[testing guide](e2e/README.md) for individual commands, coverage boundaries and
failure artifacts. Use `npm run test:unit` for a non-interactive Vitest run.

On a fresh clone, run `bash scripts/prepare-dev-placeholders.sh` once before
`cargo check` / `cargo clippy` / `cargo test` so Tauri's `dist/` and sidecar
placeholders exist (or run `cargo check --workspace --exclude lattice-desktop`
to check all library crates without Tauri placeholders).

```bash
npm run type-check
npm run type-check:e2e
npm run lint
npm run contracts:check
npm run test:unit
bash scripts/prepare-dev-placeholders.sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --lib
bash scripts/check-repository-barrier.sh
bash scripts/check-rust-layer-boundaries.sh
cargo test --locked --manifest-path scripts/rust-architecture-check/Cargo.toml
cargo test --locked --manifest-path scripts/data-contract-check/Cargo.toml
python3 scripts/check-sql-contracts.py
python3 scripts/check-tauri-command-inventory.py
```

If you add a dependency or a route to the startup path, build the renderer
and run the initial-JavaScript budget check CI enforces:

```bash
npx vite build
node scripts/check-initial-js-budget.mjs dist
```

If an IPC contract changes, also run:

```bash
npm run bindings:generate
npm run contracts:check
```

### Fast local Rust loop

- Run Rust builds, clippy, and tests **strictly one command at a time** (never
  concurrently across terminals or agents).
- In inner fix loops, run targeted tests (`cargo test --locked -p <crate> --lib <filter>`)
  and reserve `cargo clippy --workspace --all-targets -- -D warnings` for the
  final sweep or CI.
- Keep build concurrency bounded (`CARGO_BUILD_JOBS=2`, `-j 2 -- --test-threads=2`)
  to avoid thermal throttling or memory pressure on developer laptops.
- Pair `bash scripts/check-repository-barrier.sh` with
  `bash scripts/check-rust-layer-boundaries.sh` whenever touching feature or
  repository code.
- Note that `bindings-export` enables `dep:specta-typescript` and
  `dep:tauri-specta` on `lattice-desktop` itself, even though only
  `src/bin/export_bindings/main.rs` imports them. Mixing default
  `cargo test -p lattice-desktop` and `--features bindings-export` therefore
  recompiles the `lattice` lib with a different feature hash. Match `package.json`
  and CI by passing `--features bindings-export` when testing `lattice-desktop`
  alongside `export_bindings` so both share one compiled `lattice` rlib:
  `cargo test --locked -p lattice-desktop --features bindings-export --lib <filter>`.

## Repository hygiene

Do not commit assistant prompts, chat transcripts, generated audit output,
scratchpads, test reports, crash logs, or paths specific to your machine. Keep
documentation about current behavior near the code it describes; use issues or
pull requests for temporary plans and progress reports.
