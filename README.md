# Lattice

Lattice is a local-first desktop knowledge base and study studio. It indexes the files on your computer, searches them by keyword and by meaning, answers questions with clickable citations, and builds structured courses with lessons, exercises, quizzes, and flashcards.

Lattice needs no account or cloud subscription, and sends no product telemetry. Your library stays on your machine. If you choose a cloud AI provider (Anthropic Claude, OpenAI, or Google Gemini) or remote model server, only that turn's prompt and needed passages are sent to that provider; the [privacy FAQ](docs/user/faq.md#what-leaves-my-computer) lists every networked feature.

Lattice has been in development for about two years. It moved to this repository in April 2026, so the commit history here starts there; the [changelog](CHANGELOG.md#before-this-repository-to-2026-04-27) lists what it already did at the move.

## Screenshots

Screenshots from the desktop app (dark theme). Click any image to view it at full size.

| Home dashboard | Chat with citations |
| --- | --- |
| [![Home dashboard with library stats, spaces, today's journal, and saved references](docs/screenshots/dashboard.png)](docs/screenshots/dashboard.png) | [![Chat answering with clickable footnoted citations beside the highlighted source document](docs/screenshots/chat.png)](docs/screenshots/chat.png) |
| **Review** | **Explorer** |
| [![Review showing unified Git diffs, inline suggested changes, Lenses, and side-by-side AI chat](docs/screenshots/review.png)](docs/screenshots/review.png) | [![Explorer with a Rust folder tree, selected lines offering Ask a tangent, and side-by-side chat](docs/screenshots/explorer.png)](docs/screenshots/explorer.png) |
| **Learning Studio** | **Journal** |
| [![Learning Studio showing an active course with spaced-recall warm-up, citations, and lesson outline](docs/screenshots/studio.png)](docs/screenshots/studio.png) | [![Journal with rich notes, linked conversations, and side-by-side context rail](docs/screenshots/journal.png)](docs/screenshots/journal.png) |

## Quickstart

Works on **Windows 10/11 (x64)**, **macOS 13.3+ (Apple Silicon)**, and **Ubuntu 24.04 (x64)**.

### Step 1: Install Lattice

#### Option A: Download the installer

Check [Releases](https://github.com/J-Reed700/lattice/releases) for the latest **Lattice app release** (look for `Lattice_<version>_...` files — ignore the `llama-server` sidecar releases).

| System | Installer file | How to install |
| --- | --- | --- |
| **Windows 10/11 (x64)** | `Lattice_<version>_x64-setup.exe` | Double-click the `.exe`. If Windows SmartScreen warns you, click **More info** → **Run anyway**. Then open **Lattice** from the Start menu. |
| **macOS (Apple Silicon)** | `Lattice_<version>_aarch64.dmg` | Install via [Homebrew](https://github.com/J-Reed700/homebrew-tap) (`brew tap j-reed700/tap && brew install --cask j-reed700/tap/lattice`), or open the `.dmg` and drag **Lattice** to **Applications**. On first launch, if macOS blocks it, open **System Settings → Privacy & Security** and click **Open Anyway**. |
| **Ubuntu 24.04 (x64)** | `Lattice_<version>_amd64.deb` | Run `sudo apt install ./Lattice_<version>_amd64.deb`, then open **Lattice** from your apps menu. |

On macOS (Apple Silicon) with Homebrew:

```bash
brew tap j-reed700/tap
brew install --cask j-reed700/tap/lattice
```

*(If Homebrew prompts to trust a third-party tap, run `brew trust j-reed700/tap` first.)*

> Prebuilt installers cover Windows (x64), macOS (Apple Silicon), and Ubuntu 24.04 (x64); Intel Macs are not included in release builds yet (see [platform support](docs/development/platform-support.md)). If there is no `Lattice_<version>` installer on the Releases page yet (or you want the very latest `main` build), use **Option B** below.

#### Option B: Build from source

If you cloned this repo (or clicked **Code → Download ZIP** and unzipped it), run the setup script inside the folder. It installs any missing prerequisites, builds Lattice, installs it, and opens it for you. To update later, pull the latest changes (or download a fresh ZIP) and run it again. *(First run takes ~10–15 minutes and needs ~8 GB of RAM/swap.)*

- **Windows 10/11:** Double-click **`setup.cmd`** in the repo folder (or run `powershell -ExecutionPolicy Bypass -File .\setup.ps1` in PowerShell from the repo folder).
- **macOS or Linux:** Open **Terminal** in the repo folder and run:

  ```bash
  ./setup.sh
  ```

---

### Step 2: Set up AI (first launch)

The first time you open Lattice, a **Set up AI** window appears. Pick whichever path fits your setup:

#### Path A: Run locally (built-in `lattice-llama-server`, no API key)

1. In the **Set up AI** window, pick one of the recommended chat models sized to your machine's memory (Lattice includes an embedding model automatically and shows the total download size).
2. Click **Install**. Downloads run in the background and activate automatically when finished.

#### Path B: Connect an existing server (`llama-server`, Ollama, or OpenAI-compatible)

Already running a local or LAN model server? Click **Connect local server** in the **Set up AI** window (or open **Settings → Models & AI → Connections**), pick **OpenAI-compatible** (`llama-server`, vLLM, LM Studio, mlx_lm) or **Ollama**, choose your authentication method if needed (**None**, **API key**, **Basic auth**, or **Custom header**), and assign models to **Chat**, **Utility**, **Embedding**, **Learning**, and **Verifier** roles under **Settings → Models & AI → Models & Roles**.

#### Path C: Use a cloud API key (Anthropic, OpenAI, or Google Gemini)

1. Click **Use an API key instead**.
2. Choose your **Provider** (**Anthropic** for Claude is selected by default).
3. Paste your API key and click **Save key** (stored securely in your system keychain).
4. Pick a **Model** from the dropdown (for example, Claude Sonnet) and click **Use this model**.

Both **Chat** and **Learning Studio** courses now use that model immediately, with zero downloads.

> **Using your own PDFs or notes?** Choosing an API key skips local model downloads, so **chat and topic-based courses work right away**. If you later want to import PDFs, textbooks, or notes for semantic search or source-backed courses, open **Settings → Models & AI → Catalog**, download an **embedding model**, and assign it under **Settings → Models & AI → Models & Roles**.

You can switch providers, servers, or role assignments any time under **Settings → Models & AI → Connections**, **Catalog**, and **Models & Roles**.

---

### Step 3: Start your first course (Learning Studio)

1. Click **Studio** in the left sidebar (`Ctrl+7` on Windows/Linux, `⌘7` on macOS).
2. Click **Build your first program** (or **Build a program** in the top right).
3. Under **Your goal**, describe what you want to learn (for example: *"Learn introductory statistics well enough to design an experiment and interpret results"*). Optionally add what you already know.
4. Pick a course depth (**Focused course**, **Complete course**, or **Deep dive**) and your preferred session length.
5. *(Optional)* Click **Add optional materials** to attach documents from your Library or paste reference URLs. If you skip this, Lattice researches and verifies supporting web references automatically.
6. Click **Create outline**. Generating and reviewing the outline takes a few minutes depending on your model and course depth — you can watch each step live.
7. Review the outline, approve it, and open **Lesson 1** to start studying.

---

### Step 4: Finding your way around

| Sidebar view | Windows / Linux | macOS | What it's for |
| --- | --- | --- | --- |
| **Home** | `Ctrl+0` | `⌘0` | Dashboard with quick search, today's journal, recent chats, and library stats |
| **Search** | `Ctrl+1` | `⌘1` | Hybrid keyword + meaning search across your indexed files |
| **Library** | `Ctrl+2` | `⌘2` | Browse and inspect every imported document |
| **Journal** | `Ctrl+3` | `⌘3` | Daily notes, writing pages, highlights, and conversation synthesis |
| **Chat** | `Ctrl+4` | `⌘4` | Ask questions against your library with clickable citations |
| **References** | `Ctrl+5` | `⌘5` | Saved passages and bookmarked answers |
| **Explorer** | `Ctrl+6` | `⌘6` | Open a local code/project folder beside a chat that reads the files |
| **Studio** | `Ctrl+7` | `⌘7` | Courses, lessons, practice sessions, quizzes, and spaced-repetition flashcards |
| **Review** | `Ctrl+8` | `⌘8` | Review Git diffs, GitHub PRs, GitLab MRs, documents, or folders in side-by-side columns with Lenses, inline Edit mode, and AI chat |
| **Memory** | `Ctrl+9` | `⌘9` | See, correct, forget, and restore what Lattice remembers, and review memories suggested by connected apps |
| **Import** | `Ctrl+I` | `⌘I` | Add PDFs, Word docs, Markdown, code files, audio, or web URLs |
| **Command palette** | `Ctrl+K` | `⌘K` | Jump anywhere or run any action |
| **Settings** | `Ctrl+,` | `⌘,` | AI providers, API keys, local models, theme, vault mirror, and logs |

See the [Getting Started Guide](docs/user/getting-started.md) and [User Manual](docs/user/user-manual.md) for full walkthroughs.

## What Lattice does

- **Search that understands meaning.** Indexing runs locally: documents are parsed with structure-aware chunking (PDF heading typography, tables, ligature normalization), embedded on-device, and stored in SQLite + `USearch` HNSW, blending exact BM25 keywords with semantic similarity via NQC-adaptive hybrid fusion.
- **Chat with citations & tangents.** Ask questions against your library and get answers with clickable footnoted citations that open the exact source passage beside the chat. Highlight any passage or lines of code to spin off an anchored **Tangent** side-thread without derailing the main conversation.
- **Learning Studio & Practice.** Build a course from a topic or your own materials: verified outlines, structured lessons, worked examples, exercises, quizzes, hands-on sandboxed labs (Wasmtime / QuickJS), coaching/interview practice, and cited FSRS spaced-repetition flashcards with full deck/card editing.
- **Voice, on-device.** Pure-Rust `candle` Whisper transcribes speech and Kokoro reads answers and lessons aloud locally (28 English voices); imported audio becomes searchable timestamped transcripts.
- **Explorer, Review & Journal.** Browse local folders alongside a code-aware chat with per-folder semantic indexing; review Git changes, GitHub PRs, GitLab MRs, standalone documents, or folder baselines in zoomable columns with domain **Lenses** (code, prose/redline, custom rubrics) and inline **Edit mode**; or write in a journal linked to your sources and conversations.

## Architecture & under the hood

Lattice is built with a **13-crate Rust workspace** (Tauri v2, plus a standalone `lattice-sync` workspace) and a **React + TypeScript** renderer with generated TypeScript IPC bindings (`specta` / `tauri-specta`).

```text
React + TypeScript Renderer  ──(typed Tauri IPC)──▶  lattice-desktop (Tauri v2 shell, features, DI)
                                                          │
     ┌───────────────────┬──────────────────┬─────────────┴───────┬────────────────────┐
     ▼                   ▼                  ▼                     ▼                    ▼
lattice-index /    lattice-learning    lattice-git /         lattice-hub /        lattice-llm (on core)
lattice-indexing   Curriculum, labs    lattice-forge         lattice-mcp          LLM clients, embeddings,
FTS5 + USearch;    (Wasmtime/QuickJS), Pure-Rust gix +       Memory hub domain &  model downloads and
extraction, OCR    FSRS flashcards     imara-diff;           Streamable HTTP MCP  sidecar management
     │             (+ lattice-store)   GitHub/GitLab              ▲                    │ (spawns, HTTP)
     └───────────────────┴──────────────────┘                     │ (HTTP)             ▼
                         ▼                                 lattice-mcp-stdio        lattice-llama-server
        lattice-core (domain, ports, contracts,            Standalone stdio bridge  (Metal / Vulkan / CPU,
                      SQLite RW lanes)                                              128-bit OsRng bearer
                                                                                    auth, SHA-256 locked)
```

- **Local inference runtime:** Bundled `lattice-llama-server` sidecars run chat, embeddings, and cross-encoder reranking locally (Metal on Apple Silicon, Vulkan/CPU on Windows and Linux; NVIDIA/ROCm users can also point **Settings → Models & AI → Connections** at an external CUDA/ROCm `llama-server` or Ollama instance). Pre-download HTTP Range probes validate GGUF headers and KV-cache footprint (including split-GGUF shards) before downloading gigabytes. On-device Whisper STT (with a persistent thread pool) and Kokoro TTS run in pure Rust via `candle`.
- **Hybrid local retrieval:** SQLite WAL with dedicated reader/writer pools and a fair write-turn queue (`lattice-core`) paired with document-level FTS5 BM25 (with identifier phrase matching), `USearch` HNSW vector indexes, NEON/AVX SIMD hot paths, lock-free `pread` full-precision rescoring (`lattice-index`), and NQC-adaptive hybrid rank fusion.
- **Pure-Rust git & sandboxed labs:** `lattice-git` reads repositories strictly read-only through `gix` + `imara-diff` (no `git` subprocess, in-memory lockdown of `.gitattributes` filter/diff drivers). Coding labs execute in isolated Wasmtime / QuickJS runtimes.
- **Safety, testing & boundary enforcement:** Workspace-wide `unsafe_code = "deny"` (with `#[allow(unsafe_code)]` restricted to audited OS FFI, SIMD, and Wasmtime precompiled-module boundaries), plus `unwrap_used`, `expect_used`, `panic`, `unwrap_in_result`, `indexing_slicing`, and `string_slice` denied in production code, backed by a custom `syn`-based architecture checker (`scripts/rust-architecture-check`) enforcing feature isolation, zero raw process spawns outside `BoundCommand`, and transactional SQL boundaries, verified by 14,000+ Rust tests and Playwright renderer smoke suites.

### Local retrieval benchmarks

The shipped first-stage hybrid pipeline runs `Qwen3-Embedding-0.6B` on-device with NQC-adaptive hybrid rank fusion (`FusionStrategy::AdaptiveReciprocalRank` by default, alongside `TM2C2` convex combination in `lattice-core`, with **no cross-encoder reranker and no LLM query rewrites**).

Reproducible evaluation datasets (`synthetic-library-v3`, `synthetic-library-v3-terse`, and `section-context-v1`), scoring scripts, and local benchmark commands live in [`evals/retrieval/`](evals/retrieval/). Historical baseline JSON/JSONL runs committed in `evals/retrieval/results/` predate the NQC-adaptive fusion default; run the harness in [`evals/retrieval/`](evals/retrieval/) locally to measure the current pipeline on your hardware.

## Developer setup

### What the setup scripts install

| | Windows (`setup.ps1`, winget) | macOS (`setup.sh`) | Linux (`setup.sh`, apt/dnf) |
| --- | --- | --- | --- |
| Build tools | Visual Studio 2022 Build Tools (C++), Git, Python 3 | Xcode Command Line Tools | WebKitGTK 4.1, GTK, [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), C/C++ toolchain, git, curl, python3, Vulkan loader |
| Rust | rustup + toolchain pinned in `rust-toolchain.toml` | same | same |
| Node.js | Node.js LTS | Node 24 in `~/.local/share/lattice/toolchain` | same |
| Project | `npm ci` + pinned `llama-server` sidecar | same | same |
| App | NSIS installer (current user) | `Lattice.app` in `/Applications` | `.deb` or `.rpm` |

Script flags:
- **Windows:** `-Check` (report missing tools), `-Deps` (prerequisites only), `-Dev` (run `npm run tauri:dev`), `-Yes` (no prompts).
- **macOS / Linux:** `--check`, `--deps`, `--dev`, `--yes`. On Arch Linux, use `./setup.sh --dev`.

### Set up by hand

You'll need Node.js 20.19+ or 22.12+ (CI uses 24), `rustup` (`rust-toolchain.toml` pins the Rust version), and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS. `npm run dev` (or `npm run tauri:dev`) runs `scripts/ensure-sidecar.mjs` first, installing or updating the pinned `llama-server` sidecar automatically when missing or out of date (see [crates/lattice-desktop/binaries](crates/lattice-desktop/binaries/README.md)).

```bash
npm ci
npm run dev
```

To pre-fetch or verify the sidecar binaries manually, run `bash crates/lattice-desktop/scripts/fetch-llama-binaries.sh`. The frontend can run on its own with `npx vite` (port 5173), but anything that talks to the Rust backend needs the Tauri dev process.

### Repository layout

```text
.
├── crates/
│   ├── lattice-audio/      # On-device speech synthesis (Kokoro) and recognition (Whisper) engines
│   ├── lattice-core/       # Domain, application ports, contracts and shared runtime; no Tauri
│   ├── lattice-desktop/    # The Tauri app: features, infrastructure, commands,
│   │                       # migrations, sidecar binaries and app configuration
│   ├── lattice-forge/      # GitHub and GitLab HTTPS adapters for Review
│   ├── lattice-git/        # Read-only pure-Rust git & diff adapter (gix, imara-diff)
│   ├── lattice-hub/        # Headless memory hub domain, authorization policy, ports and use cases
│   ├── lattice-index/      # Passage (FTS5) and vector (USearch HNSW) indexes
│   ├── lattice-indexing/   # Document indexing, extraction, watched folders and OCR; commands stay in the app
│   ├── lattice-learning/   # Learning Studio's engine; its plugin stays in the app
│   ├── lattice-llm/        # LLM clients, llama-server sidecars, embeddings and model downloads;
│   │                       # no Tauri runtime, its commands stay in the app
│   ├── lattice-mcp/        # Stateless Streamable HTTP MCP transport and auth guard for the memory hub
│   ├── lattice-mcp-stdio/  # Standalone stdio-to-Streamable-HTTP bridge for the memory hub
│   ├── lattice-store/      # Shared SQLite repositories: documents, chunks, embeddings, notes
│   ├── lattice-sync/       # Experimental PostgreSQL sync service (its own workspace)
│   └── vendor/             # Vendored third-party crates, outside the workspace
├── src/                    # React and TypeScript frontend
├── e2e/                    # Playwright renderer journeys and native desktop tests
├── evals/                  # Retrieval, grounding and memory eval sets and results
├── docs/                   # Architecture, ADRs, design docs and user docs
├── scripts/                # Repository checks and developer utilities
└── Cargo.toml              # Rust workspace: the 11 crates above (excludes lattice-sync and vendor)
```

See [Rust architecture](docs/RUST_ARCHITECTURE.md), [platform support](docs/development/platform-support.md), and [CONTRIBUTING.md](CONTRIBUTING.md) for architecture rules and checks.

### Development checks

Frontend:

```bash
npm run type-check
npm run type-check:e2e
npm run lint
npm run contracts:check
npm test -- --run
npx vite build && node scripts/check-initial-js-budget.mjs dist
```

Production renderer smoke tests (Chromium and WebKit, simulated desktop IPC):

```bash
npx playwright install --with-deps chromium webkit
npm run test:e2e
```

Desktop backend (run from the repository root — `.cargo/config.toml` enables offline SQLx and test stack sizing automatically; on a fresh clone, run `bash scripts/prepare-dev-placeholders.sh` once to create the `dist/` and sidecar placeholder files Tauri's build script expects, or check all library crates without Tauri placeholders via `cargo check --workspace --exclude lattice-desktop`):

```bash
bash scripts/prepare-dev-placeholders.sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --lib
```

Architecture and contract checks:

```bash
cargo test --locked --manifest-path scripts/rust-architecture-check/Cargo.toml
cargo test --locked --manifest-path scripts/data-contract-check/Cargo.toml
bash scripts/check-repository-barrier.sh
bash scripts/check-rust-layer-boundaries.sh
python3 scripts/check-sql-contracts.py
python3 scripts/check-tauri-command-inventory.py
```

### Publishing a release

In GitHub, open **Actions → Release → Run workflow** on `main`. It builds the Windows (x64), macOS (Apple Silicon), and Ubuntu 24.04 (x64) installers and creates a draft release. Verify the installer files, then publish it with **"Set as the latest release"** checked.

## Contributing

Contributions, bug reports, and pull requests are welcome. Inspect the code, run the local checks above, browse open issues, or open a pull request — see [CONTRIBUTING.md](CONTRIBUTING.md) for architecture conventions and setup details.

## License

Lattice is available under the [MIT License](LICENSE).
