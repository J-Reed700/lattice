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

- **Zero product telemetry:** Default and release builds send no analytics or crash reports and do not link OpenTelemetry exporters (OTLP trace export is an opt-in developer Cargo feature, `--features otel`, disabled by default). See the [privacy FAQ](docs/user/faq.md#what-leaves-my-computer) for every optional networked feature.
- **Bundled inference sidecars:** `lattice-llama-server` binaries are pinned by SHA-256 in `crates/lattice-desktop/scripts/llama-server.lock`, listen only on loopback (`127.0.0.1`), authenticate requests with a per-launch 128-bit `OsRng` bearer token, and are tied to the parent process lifetime through `BoundCommand` (macOS kqueue watcher, Linux `PR_SET_PDEATHSIG`, Windows Job Objects).
- **Read-only Git access:** `crates/lattice-git` inspects local repositories in-process via `gix` and `imara-diff` without invoking a `git` subprocess, avoiding untrusted `.gitattributes` filter/diff driver execution.
- **Sandboxed coding labs:** Learning Studio JavaScript and Python exercises run in isolated QuickJS and Wasmtime guest runtimes inside a separate lab-runner child process.
- **Credentials & backups:** Provider API keys, self-hosted server credentials, Hugging Face tokens, and optional GitHub/GitLab tokens are stored in the OS keychain (macOS Keychain, Windows Credential Manager, or Linux Secret Service). Optional off-device backup archives use Argon2id + ChaCha20-Poly1305 authenticated encryption.
- **Local storage at rest:** The local SQLite database, vector index, and imported file copies are protected by OS user permissions rather than app-level encryption; enable full-disk encryption (FileVault, BitLocker, or LUKS) to protect data at rest.
- **Unsigned installers:** Pre-built installers are not currently code-signed or notarized. Verify downloads against the release's `SHA256SUMS.txt` before running them.
