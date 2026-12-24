# Bootstrap (composition root)

Startup and shutdown for the Tauri app. `crates/lattice-desktop/src/main.rs` calls into this
module; everything else about the app is built by the DI container it creates.

Startup wiring names every feature it starts, so it is the composition root,
not infrastructure. It is also a leaf: only the crate entry points (`main.rs`,
`lib.rs`, `bin/*`) may reference `crate::bootstrap`. The architecture ratchet
enforces this as `composition-root-import`
(`scripts/rust-architecture-check`).

## Module structure

```
bootstrap/
├── mod.rs                       # Re-exports + show_error_dialog
├── app.rs                       # initialize_app: the startup sequence
├── startup_reconciliation.rs    # Startup sweeps: re-exports the four below
├── startup_reconciliation/
│   ├── download_sessions.rs     # Stale downloads, orphaned sessions
│   ├── library_sweeps.rs        # Who owns the library files (the sweep gate), and the sweeps of what no row claims
│   ├── model_files.rs           # Model directories with no model record
│   └── turns.rs                 # Stuck turns, interrupted verifications
├── background_workers.rs        # Owns worker handles so shutdown can wait on them
└── shutdown.rs                  # graceful_shutdown
```

Setup steps with no feature imports stay in `infrastructure/setup/`, and this
module calls them:

```
infrastructure/setup/
├── directories.rs               # setup_app_directories, setup_model_directory
├── database.rs                  # setup_database: open lattice.db + run migrations
├── observability.rs             # setup_tracing (see infrastructure/observability)
├── indexing_config.rs           # indexing config file shape
├── renderer_shutdown.rs         # Lets the renderer finish writes before quit
├── renderer_shutdown_macos.rs   # Routes AppKit Quit through the same save gate
└── tests.rs
```

## Startup order (`main.rs`)

1. `tauri_plugin_single_instance`: a second launch focuses the running window
   instead of starting another backend.
2. `infrastructure::setup::setup_tracing()`: stdout + daily log file,
   optional OpenTelemetry export.
3. `infrastructure::setup::renderer_shutdown::install(app)`.
4. `initialize_app(app)` (`app.rs`), which blocks on `initialize_app_async`:
   - `setup_app_directories`: creates the Tauri app data dir
     (`~/Library/Application Support/tech.lattice.app/` on macOS);
   - `setup_model_directory`: creates `<app_data>/models`;
   - `setup_database(<app_data>/lattice.db)`: opens the pool (WAL, foreign
     keys on, corrupt files moved aside) and applies every pending sqlx
     migration from `crates/lattice-desktop/migrations/`;
   - wires the security context, reads `settings.json`, builds
     the DI `Container`, and starts background work (auto-backup scheduler,
     stale-download reconciliation, orphaned session and model-file cleanup).
5. `lattice::plugins::init_plugins()` registers the feature plugins.

If initialization fails, the error is logged, shown with `show_error_dialog`
(blocking), `graceful_shutdown` runs, and the process exits with status 1.
Tauri would otherwise turn a setup-hook `Err` into an abort inside a macOS
callback.

## Shutdown

`graceful_shutdown(app_handle)` runs on exit and on failed startup. It closes
background task admission and cancels workers, then in order:

1. stops every `llama-server` sidecar and waits for it to exit
   (`SidecarRegistry::kill_all_and_wait`), while tasks, jobs and workers finish;
2. flushes the search indexes. The vector index flush has no time limit of its
   own, because one cut off part way leaves no manifest and the next launch
   rebuilds the index; only the limit on everything before the database close
   holds it;
3. closes the database, in a window of its own that the earlier phases cannot
   use up;
4. flushes tracing.

The time limits are the constants at the top of `shutdown.rs`.

Before any of that, `renderer_shutdown::defer` holds a window close or quit
until the renderer has finished its pending repository writes:

- The renderer acknowledges the request first, and only then saves. The one
  deadline is on that acknowledgement: a renderer that never answers is hung or
  gone, and the app exits without it. Once it has answered, saving takes as long
  as it takes.
- When the renderer could not save, or the request could not be sent to a window
  that is open, the app stays open.
- `renderer_shutdown_macos.rs` routes AppKit's Quit menu and Dock Quit through
  the same gate.

## Error messages

Setup functions return `String` errors written for end users: what failed and
where, a "Possible causes" list, a "Suggested actions" list, then the original
error.

## Testing

```bash
cd crates/lattice-desktop
cargo test --lib bootstrap
cargo test --lib infrastructure::setup
```
