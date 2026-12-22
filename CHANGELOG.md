# Changelog

All notable changes to Lattice will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **Memory** (`/memory`, ⌘9): one page for everything Lattice remembers. Add, search, check, correct, forget and restore memories, see the words each came from and its earlier versions, and change which chats use it. Restoring a memory never shares it more widely than before, and memories suggested by connected apps wait in **Proposals** for you to accept
  - Migrations `20261221180000_memory_control_plane.sql`, `20261221190000_memory_forget_requested_here.sql`
- **Memory Hub settings** (**Settings → Storage & Backups → Memory Hub**): run the Hub inside the app, connect to a Hub on another machine, set each space's sensitivity, create and revoke tokens for AI apps with a preview of what each can read, and read the access log. A saved Hub token is only ever sent to the Hub it was saved for
- **Where a document came from**: the Library's **Related** panel names the app or device that added a document through the Memory Hub, and warns about untrusted sources
- **Review for documents, folders, and Lenses**: Review now works on standalone documents and local folder baselines in addition to Git diffs, GitHub PRs, and GitLab MRs, with domain Lenses (Code, Prose/Redline, General, and custom rubrics)
- **Full flashcard CRUD & schedule controls**: create, edit, convert, pause, reset, and organize decks and cards directly inside Learning Studio Recall
- **NQC-adaptive hybrid retrieval & hardened PDF structure extraction**: unified PDF/document ligature and soft-hyphen normalization, rotated-overlay filtering, resilient typographic heading detection with leaf-first breadcrumbs, FTS5 identifier phrase matching, and NQC-adaptive hybrid rank fusion
- **Reorganized Settings**: grouped into 6 domains (**General**, **Models & AI**, **Search & Indexing**, **Storage & Backups**, **Studio & Review**, **System**) with unified self-hosted server management under **Connections**, **Catalog**, and **Models & Roles**
- **Every English Kokoro voice in Read aloud**: all 28 American and British voices, grouped by accent with hexgrad's grade for each. American voices read with American phonemes. They come as a second download of about 21 MB, **Kokoro 82M: more voices**; an install that has the first download keeps working and does not fetch it again
- **Conversation outline**: a collapsible rail on the right of chat shows your current message, opens numbered previews for jumping through long conversations, and provides previous, next, and latest-message controls. Its expanded preference is remembered.
- **Voice conversations**: a mic beside Send in every chat, in Conversation, Explorer and the Tutor. Press it and talk: Whisper hears you, the turn goes out as an ordinary message, Kokoro says the reply as it is written, and it listens again. Talking over a reply stops it. Whisper Tiny downloads from the Read aloud settings, and on an x86 PC Whisper now hears a short sentence in a few seconds rather than half a minute.
- **Explorer** (`/explorer`, ⌘6): a folder from disk beside a chat
  - Pick a folder once; the tree, the viewer and the model's tools stay inside it until you close it
  - Back and forward through the files opened (‹ › above the file, ⌘[ and ⌘])
  - Hide and show the folder tree (button at the left of the scope bar, ⌘\)
  - A line link whose path isn't in the folder (often just the file name) finds the file: one match opens at the cited lines, several are listed to pick from. The file found or picked is remembered for that folder, so the same link opens straight away; files read stay cached and are re-read in the background after a minute
  - Folder settings: each folder has its own system prompt and space (General by default), from its ⋯ menu or the scope bar. Its threads live in that space, which sets the library they search; changing it moves them. Migration `20261003100000_explorer_folder_settings.sql`
  - Read-only code viewer with line selection, syntax highlighting for about 45 languages (C and C++, Markdown with highlighted code fences, CMake, shell and more) loaded on demand, code folding, bracket matching and ⌘F find; the Studio lab editor shares the same language registry and colours
  - Explorer threads read the folder (`list_directory`, `read_file`, `search_files`, `find_files`, `search_folder`), can still search the web and the library, and answer with `path:10-24` line references that open in the viewer
  - Per-folder semantic index under `<data_dir>/folder-index/`, outside `lattice.db`: passages in SQLite with FTS5 plus a vector file, dense and BM25 results fused by reciprocal rank, kept current by a file watcher
  - Index progress in passages, percent and time left, in the scope bar, above the chat composer and in the log
  - Paused folder indexes finish in the background once the open folder's index is done: the most recently opened first, one at a time, without a watcher; opening a folder pauses that until its own run is done
  - **Your folders** on the start screen: every opened folder with its index status, size, threads and last-opened time; pin, rename, delete index, and remove (optionally with the folder's threads). No index is deleted unless you ask
  - Migration `20261002100000_conversation_explorer_root.sql` binds a conversation to its folder through `conversations.explorer_root`; `20261002110000_explorer_folders.sql` keeps the folder list
- **Tangents on code**: pick lines in Explorer (or Review) and ask a side conversation about just those lines
  - **Ask a tangent** (or **T**) opens a question box under the lines; the answer is a card under them with the lines quoted, a follow-up box and **Open in panel**. A branch mark in the gutter opens and closes each tangent's card, and goes grey when the file no longer has the quoted lines
  - It is the same tangent as a tangent of a reply: it lists in the chat's Tangents panel, becomes a conversation with **Make conversation** and leaves with its thread. Its transcript opens with the lines as quoted, so it stays true when the file changes or when a review's commit is not what is on disk
  - **Explorer | Reviewer** switch in both headers, carrying the folder, the open file and the line (`/review?root=&path=&line=`, `/explorer?root=&path=&line=`)
  - Migration `20261212000000_code_tangents.sql`; commands `create_code_tangent`, `list_code_tangents` and `list_code_tangent_summaries` (the counts a list of files shows, in one read)
- **Handling a change in Review**: swipe through the files, zoom, and act on the lines you are reading
  - Three zoom levels with one gesture: the **map** (every file as a tile with a thumbnail of where it changed), the **strip**, and **focus** (one file across the whole width, its unchanged lines open). Pinch, ⌘= and ⌘-, or the buttons in the line under the columns; **z** toggles the map; a file grows out of its tile instead of jumping. Code size is separate (⌥⌘= and ⌥⌘-) and remembered
  - Two-finger swipes snap to a file; the file list is a filmstrip with thumbnails, tangent and discussion counts and a check for viewed files, and drag scrubs through it
  - Pick lines (their numbers, or select text): a bar floats against them with **Comment** (c), **Suggest** (⇧C), **Ask** (t) for a tangent, **Copy link** (y) and **Explore** (e). Tangents sit under their lines with a ring in the gutter; hovering a marker previews it
  - A progress line under the columns: files viewed, comments waiting, and **Submit review** (moved there from the toolbar) or **Send comments to chat**; the submit dialog says what it will send
  - `/review?root=&path=&line=` opens the repository's uncommitted changes with that file and line in focus
- **Edit mode in Review**: fix what the review finds without leaving it
  - **Edit** in the toolbar (⌘E, and **Toggle Edit mode** in the command palette) turns the new version of each file into an editor, for reviews of the files on disk: uncommitted changes, and a branch with its uncommitted changes. The changes are drawn again as you type, and comments, tangents, picked lines and gutter marks stay with their lines as lines come and go. A review of commits, or of staged changes, says why Edit is off
  - ⌘S (or the button in a column's header) saves a file; a dot in the column and on its tile in the file list marks edits that are not saved, which stay while you swipe away or zoom to the map. Saving is Explorer's: against the version you started from, with a conflict dialog (Compare, Keep mine, Use the disk version) when the file changed, and the file's line endings and byte order mark kept. Review never stages, commits, creates, renames or deletes a file
  - Turning Edit on reads an out-of-date round again first, and once more if a file turns out to differ from it; turning it off asks about unsaved work, and refreshes the review into a new round if anything was saved, so the diff and the comments catch up
  - **Apply** on a comment's suggestion puts it in the file (with **Undo**), and on the chat's draft accepts the draft first; lines that moved are said so and nothing is written
  - **Include my uncommitted changes** in the comparison picker's Branch tab (for the checked-out branch) reviews a branch together with the work not yet committed to it, as a range from the base to the files on disk
- **Learning Studio** (`/studio`, ⌘7): programs built from your sources with curriculum, practice, sandboxed labs, assessment evidence, a canvas, portability packs and Recall
  - Lab edits save durably with revision conflicts and recovery, in a multi-language code editor
  - Studio navigation grouped into five tabs

### Changed
- **Performance & hot-path hardening**: NEON/AVX SIMD cosine similarity on unaligned slices, O(N) SSE stream buffering, compiled static regexes, split-GGUF memory estimation, persistent Whisper thread pool, and removal of arbitrary internal truncation caps in favor of pagination/streaming
- **Rust safety & lifecycle hardening**: workspace-wide `#![deny(unsafe_code)]` and clippy panic/indexing denials, safe UTF-8 char-boundary chunking, durable shutdown flushing, and cleaner process/Wasmtime lifecycle boundaries
- The navigation rail can be collapsed to icons on a wide window (**Collapse** at its bottom); the choice is remembered
- **Study left the rail**: flashcard decks moved into Learning Studio; the `study` backend stays and powers Recall
  - Explorer took Study's ⌘6 slot
- Startup JavaScript is back under the 1,050,000-byte budget checked by `scripts/check-initial-js-budget.mjs`: icon, date and command-menu code now loads with the page that uses it
- Learning Studio's library text read moved behind a repository so the repository-barrier and layer-boundary checks pass
- **Developer scripts**: `npm run dev` and `npm run build` now run `tauri dev` and `tauri build`. The old launchers under `scripts/dev/` and `scripts/build/` are gone, with their `build:*`, `checksums` and `bundle:python` shortcuts: they built a Python backend and sidecar the app no longer has, asked Cargo for features that don't exist, and their `kill`, `restart` and `clean-all` commands killed every Node and Cargo process on the machine. The eval-integrity workflow now runs every test in `scripts/` and `scripts/catalog/`, whatever it is named, which picks up five that no workflow ran
- **Studio's Sources list pages instead of running on forever**: the Library column of an active program shows 10 sources at a time, with first/previous/next/last controls and a 10/25/50/100 per-page choice above the list. The choice is remembered, a new filter or search starts again at page 1, and opening a search match turns to the page that holds it
- **Search and download failures say what went wrong**: the four search commands return a real error instead of a failure inside a successful reply, so the command palette and search show the backend's reason; download, Hugging Face and search messages add the detail after a generic message ("Network error: connection reset")
- **Backend structure**: the dependency cycle between 16 features is down to 4 (conversation, daily notes, explorer, vault), and a `feature-cycle` rule in `scripts/rust-architecture-check` fails CI when a new one forms. Shared types moved into `domain/` and `application/`, the twelve largest backend files were split by responsibility, and `Result<_, String>` errors were replaced with `AppError` and `ApiError`
- **Smaller files**: 38 more large backend files (search, indexing, downloads, models, tags, Learning repositories, DTOs, lesson generation and curriculum planning, settings contracts, IPC, the explorer index, the web archive, Whisper transcription, document storage) and 9 of the largest React components and hooks (chat panel, composer, message, library browser, practical workbench, search and tuning settings) were split by responsibility; behaviour and import paths are unchanged
- **BREAKING**: FTS5 schema changed from chunk-level to document-level; existing databases are automatically migrated on startup and the FTS5 index is rebuilt from existing chunks with no manual steps required

### Fixed
- **Deleting or regenerating a message erased the summary of the rest of a long chat**: the summary ends on the latest answer, so a regenerate, a delete inside it, or a memory correct/forget dropped it, and the next compaction summarised only what came after; the earlier conversation then reached the model only through memory items and recall. Compaction now folds those earlier messages back into the summary without re-extracting memory items: after each answer, page by page until it has caught up or its time runs out, and one page per `/compact`
- **Forgotten memory could come back through the summary**: text a user told memory to forget is cut out of everything the summariser reads (normal compaction, the refold above, full rebuilds, and the note "Continue in new chat" writes) and replaced with `[forgotten]`. The summariser is also told which facts were forgotten, so a later message that repeats or corrects one is left out too (in that note as well), and a memory item a rebuild extracts again from forgotten text is dropped before it is reviewed or stored
- **Background jobs queued in the same millisecond could run out of order**: job listings and the next-job pick broke ties on `created_at` by random job id; they now use insertion order (`rowid`), so jobs queued in a loop run first in, first out
- **Explorer file links returned unrelated files**: abbreviated paths such as `crash/mod.rs:57` now open the unique matching path at the cited lines instead of listing every `mod.rs`. Matching keeps all named folders, supports omitted intermediate folders, and offers a choice only among equally strong matches.
- **Chat messages piled on top of each other and stayed that way** (most often after deleting a message): every window focus, including the one that closes the delete confirmation, called the virtualizer's `measure()`, which forgets every row's height. Rows that did not change size were never measured again, so long answers fell back to the 320px estimate and overlapped. The refresh now re-reads the viewport and re-measures the rows on screen without forgetting the rest (`VirtualizedMessageList.tsx`)
- **`/compact` was invisible**: it runs the utility model for a minute or more, but the only sign was a toast that vanished after a few seconds, sending stayed open, and a refusal went to a banner elsewhere
  - A row at the end of the thread says "Compacting context…" with a timer while it runs, then how many messages were summarized (with the summary on request) or why it could not compact, until dismissed
  - Sending waits while it runs (the composer says so); the draft is kept
  - The state lives in `compactionStore`, so leaving the chat or Explorer mid-run and coming back still shows it
- **File references in Explorer answers that were not clickable**: only `path:10-24` written as inline code became a link, so references in brackets, lists, prose or markdown links were plain text
  - One scanner (`TiptapEditor/extensions/fileRefs.ts`) reads the formats models actually use: `path:12`, `path:10-24` (any dash), `path:12:5`, `path#L10-L24`, `path:L12`, `path(12)`, `path (lines 10–24)`, `path, line 12`, `path L12`, `lines 10–24 of path`, lists such as `[a.rs:1; b.rs:2-3]` and `main.rs:9, 64-67`, bold or backticked paths with lines after them, absolute and Windows paths, `file://` addresses, and file paths named without lines (`src/lib/api.ts`), which open the file
  - It leaves times, ratios, hosts, URLs, versions and dotted names (`self.status`, "Node.js") alone
  - A markdown link whose address is a file in the folder (`[the entry](src/main.rs#L20)`) opens it; Tiptap's link check had been dropping such links as it parsed them
- **Deep research stopped after its first round**: once the first round had found anything, the model lost the web search tool and was never told it was in deep research, so a "second round" could only reopen a link the first had found
  - Deep research keeps web search (and Wikipedia, when on) after its first round, and the model is told to search again for what that round left uncovered, several calls per reply, without repeating the searches listed
  - The banner over a later round says what the model went back for ("searching again for …", "reading 1 more page") instead of always promising another round of deep research
- **Chat answers that stopped mid-thought with raw `<tool_call>` text**
  - The last round's "answer now, no tools" instruction went in as a system message, which llama.cpp merges into the top of the prompt, so the model never read it and kept writing calls as text. It is now the last user message
  - A call written as text in the last round is cut from the answer, which ends with a note that the turn ran out of tool rounds and can be continued
  - Explorer turns get 10 tool rounds instead of 5, and a turn whose context window is full answers at once rather than spending rounds on results with no room left
- **FTS5 trigger bug causing duplicate search results**:
  - FTS5 now properly aggregates chunks into document-level entries (one entry per document)
  - Search results no longer contain duplicate document IDs
  - Hybrid search (BM25 + vector) now merges correctly without duplicates
  - BM25 scoring is now calculated per document rather than per chunk, eliminating chunk-level index bloat

## Before this repository (to 2026-04-27)

Lattice was in development for well over a year before it moved to this repository on 2026-04-27. Its earlier history lives in a previous repository; this section lists what it already did when it moved.

### Added

#### Core Features
- **Note Management**
  - Create, edit, and organize markdown notes
  - Full markdown support with live preview
  - Syntax highlighting for code blocks
  - Support for tables, lists, and formatting
  - Auto-save functionality

- **Search & Discovery**
  - Fast full-text search (FTS5)
  - Semantic search using AI embeddings
  - Hybrid search combining both approaches
  - Fuzzy matching for typo tolerance
  - Search-as-you-type with live results
  - Contextual search with BM25 ranking

- **AI-Powered Features**
  - Automatic tag generation based on content
  - Semantic similarity detection
  - Smart content connections
  - Embedding-based search (~400MB model)
  - Local inference (all processing on-device)

- **Linking & Connections**
  - Bidirectional wikilinks ([[note-name]])
  - Automatic backlink detection
  - Mentions and references (@-mentions)
  - Link autocomplete
  - Visual backlink panel

- **Organization**
  - Hierarchical tag system
  - Tag autocomplete
  - Tag-based filtering
  - Color-coded tags
  - Tag management interface

- **Daily Notes**
  - Quick daily note creation
  - Template support
  - Date navigation
  - Quick capture functionality
  - Calendar view

#### User Interface
- **Modern Design**
  - Clean, minimalist interface
  - Dark mode and light mode
  - Responsive layout
  - Smooth animations
  - Accessible design (WCAG compliant)

- **Command Palette**
  - Quick actions (Cmd/Ctrl+K)
  - Fuzzy search for commands
  - Keyboard-first navigation
  - Recently used commands

- **Keyboard Shortcuts**
  - Complete keyboard navigation
  - Vim-style keybindings (optional)
  - Customizable shortcuts
  - Context-aware shortcuts
  - Quick reference guide (Cmd/Ctrl+?)

- **Components**
  - Note editor with toolbar
  - File tree browser
  - Search results panel
  - Tag manager
  - Settings panel
  - Model download progress

#### Technical Features
- **Performance**
  - Handles 10,000+ notes efficiently
  - Search results in <100ms
  - Lazy loading for large vaults
  - Optimized rendering
  - Efficient memory usage

- **File System**
  - File watcher for external changes
  - Auto-sync with file system
  - Support for external editors
  - Conflict detection
  - Safe concurrent editing

- **Data & Storage**
  - SQLite database with FTS5
  - Vector index for embeddings
  - Automatic backups
  - Export to multiple formats (MD, HTML, JSON)
  - Import from various sources

- **Privacy & Security**
  - All data stored locally
  - No cloud sync required
  - No telemetry or tracking
  - Offline-first design
  - Encrypted exports (optional)

#### Platform Support
- **Windows**
  - Windows 10 1809+ (64-bit)
  - MSI installer
  - Start Menu integration
  - File associations

- **macOS**
  - macOS 10.15+ (Catalina or newer)
  - Intel and Apple Silicon support
  - DMG installer
  - Dock integration
  - Spotlight integration

- **Linux**
  - Ubuntu 20.04+, Debian 11+, Fedora 34+
  - .deb packages
  - AppImage (universal)
  - Desktop file integration
  - System tray support

### Technical Stack
- **Frontend**: React 18, TypeScript, Vite
- **Backend**: Rust, Tauri 2.0
- **Database**: SQLite with FTS5
- **AI Models**: Sentence Transformers (ONNX)
- **Search**: Hybrid (BM25 + Vector)
- **UI Components**: Radix UI, TailwindCSS

### System Requirements
- **RAM**: 4GB minimum, 8GB recommended
- **Storage**: 2GB free (includes models)
- **Internet**: Required only for initial model download

### Known Limitations
- Initial model download (~400MB) required on first run
- Large documents (>50MB) may be slow to process
- Vector search limited to 10,000 chunks per query
- No cloud sync (by design - local-first)

### Migration Notes
- First release - no migration needed
- Creates lattice at `~/Documents/Lattice` by default
- Models stored in app data directory

### Security
- No external network calls after initial setup
- All processing done locally
- No user data collection
- No analytics or telemetry

### Documentation
- Installation guide (INSTALLATION.md)
- Build guide (BUILD_GUIDE.md)
- User manual (README.md)
- API documentation
- Architecture documentation

### Credits
Special thanks to:
- Tauri team for the excellent framework
- ONNX Runtime for efficient inference
- Sentence Transformers for embedding models
- All beta testers and early adopters

---

## Version History

### How to Read This Changelog

- **Added**: New features
- **Changed**: Changes in existing functionality
- **Deprecated**: Soon-to-be removed features
- **Removed**: Removed features
- **Fixed**: Bug fixes
- **Security**: Security fixes

### Version Numbering

We follow Semantic Versioning:
- **MAJOR** (1.x.x): Incompatible API changes
- **MINOR** (x.1.x): New features, backwards compatible
- **PATCH** (x.x.1): Bug fixes, backwards compatible

### Support Policy

- **v1.x**: Supported until v2.0 release
- Security updates for latest version only
- Bug fixes in latest minor version

---

[Unreleased]: https://github.com/J-Reed700/lattice/commits/main
