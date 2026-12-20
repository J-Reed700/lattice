# Security Policy

## Supported Versions

Security fixes are applied to `main` and shipped in the latest `1.0.x` desktop release.

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately through [GitHub Security Advisories](https://github.com/J-Reed700/lattice/security/advisories/new). Include:

- A description of the vulnerability and its impact.
- Minimal reproduction steps or a proof of concept.
- The version or commit hash tested and your operating system.

You should expect an initial acknowledgment within 72 hours and a status update once the issue is reproduced and triaged.

## Security Model & Boundaries

Lattice is a local-first desktop application designed around explicit trust boundaries:

- **No product telemetry:** Lattice sends no analytics or crash reports. The switches under **Settings → System → Privacy** are off by default, and this version sends neither. OpenTelemetry trace export is a developer tool: it runs only when `OTEL_ENABLED=true` or `OTEL_TRACES_EXPORTER=otlp` is set. Release 1.0.0-r18 and earlier include the exporter, switched off. Releases built after it include it only in builds with the `otel` Cargo feature (`--features otel`), which is off by default. The [privacy FAQ](docs/user/faq.md#what-leaves-my-computer) lists every optional networked feature.
- **Bundled inference sidecars:** `lattice-llama-server` binaries are pinned by SHA-256 in `crates/lattice-desktop/scripts/llama-server.lock`, listen only on loopback (`127.0.0.1`), authenticate requests with a per-launch 128-bit `OsRng` bearer token, and are tied to the parent process lifetime through `BoundCommand` (macOS kqueue watcher, Linux `PR_SET_PDEATHSIG`, Windows Job Objects).
- **Git repositories read in-process:** `crates/lattice-git` reads local repositories with `gix` and `imara-diff` and never starts a `git` subprocess. Before reading one, it drops every `filter` and `diff` driver from the repository's configuration, in memory only, so a `.gitattributes` line can't make it run a program. It also pins `core.symlinks`, so reading never writes a probe file into the worktree.
- **Sandboxed coding labs:** Learning Studio JavaScript and Python exercises run in isolated QuickJS and Wasmtime guest runtimes inside a separate lab-runner child process. Project labs run in Docker or Podman. They use app-owned images and commands, never ones a learner or model supplies. Each container has no network, a read-only root filesystem, all capabilities dropped, `no-new-privileges`, an unprivileged user, and CPU, memory and process limits.
- **Credentials:** Provider API keys, self-hosted server credentials, Hugging Face tokens, and optional GitHub/GitLab tokens are stored in the OS keychain (macOS Keychain, Windows Credential Manager, or Linux Secret Service).
- **Backups:** Optional off-device backup archives are encrypted with ChaCha20-Poly1305 under a 256-bit master key. Each archive carries that key wrapped twice: once under a key derived (HKDF) from a 24-word recovery code, and optionally under an Argon2id key from a passphrase. The master key itself is kept in the OS keychain. Where there is no keychain (for example, headless Linux), it falls back to a `0600` file in the app data folder.
- **Local storage at rest:** The local SQLite database, vector index, and imported file copies are protected by OS user permissions rather than app-level encryption; enable full-disk encryption (FileVault, BitLocker, or LUKS) to protect data at rest.
- **Unsigned installers:** Installers aren't signed with a publisher identity. macOS builds are ad-hoc signed and not notarized, and Windows and Linux packages are unsigned. Check each download against the release's `SHA256SUMS.txt` before running it. That file is published next to the installers, so it shows a download arrived intact, not who built it.
