#!/usr/bin/env node
/**
 * Lightweight, cross-platform preflight ensuring the pinned `llama-server`
 * sidecar binary is present in `crates/lattice-desktop/binaries/` and (in dev
 * mode) synced beside `target/debug/` so `npm run tauri:dev` and bundled
 * release builds never start without a working sidecar.
 *
 * - Reads pinned release/repo/SHA-256 directly from
 *   `crates/lattice-desktop/scripts/llama-server.lock`.
 * - Instant stat-only no-op when binaries are already present and up to date.
 * - On a fresh clone, fetches the matching host binary from the pinned GitHub
 *   release and verifies its SHA-256 before moving it atomically into place.
 * - In `--sync-dev` mode, falls back to a system `llama-server` (e.g. Homebrew)
 *   if offline, and keeps `target/debug/llama-server(.exe)` synced without
 *   touching `build.rs` `rerun-if-changed`.
 */

import { createHash } from 'node:crypto';
import {
  chmodSync,
  copyFileSync,
  createWriteStream,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  statSync,
  unlinkSync,
} from 'node:fs';
import { pipeline } from 'node:stream/promises';
import { Readable } from 'node:stream';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
export const DEFAULT_REPO_ROOT = path.resolve(SCRIPT_DIR, '..');

/**
 * Parse `crates/lattice-desktop/scripts/llama-server.lock`.
 * @param {string} content
 * @returns {{ release: string, repo: string, hashes: Record<string, string> }}
 */
export function parseLockFile(content) {
  let release = '';
  let repo = '';
  /** @type {Record<string, string>} */
  const hashes = {};

  for (const rawLine of content.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) continue;
    const parts = line.split(/\s+/);
    if (parts[0] === 'release' && parts[1]) {
      release = parts[1];
    } else if (parts[0] === 'repo' && parts[1]) {
      repo = parts[1];
    } else if (parts[0] === 'sha256' && parts[1] && parts[2]) {
      hashes[parts[2]] = parts[1].toLowerCase();
    }
  }

  if (!release || !repo) {
    throw new Error('llama-server.lock is missing required `release` or `repo` entry');
  }
  return { release, repo, hashes };
}

/**
 * Resolve host target triple and required sidecar binaries for a platform/arch.
 * @param {NodeJS.Platform} platform
 * @param {string} arch
 * @returns {{ triple: string, binaries: Array<{ stem: string, file: string, targetName: string, primary: boolean }> }}
 */
export function resolveHostSpec(platform = process.platform, arch = process.arch) {
  if (platform === 'darwin' && arch === 'arm64') {
    return {
      triple: 'aarch64-apple-darwin',
      binaries: [
        {
          stem: 'llama-server',
          file: 'llama-server-aarch64-apple-darwin',
          targetName: 'llama-server',
          primary: true,
        },
      ],
    };
  }
  if (platform === 'darwin' && arch === 'x64') {
    return {
      triple: 'x86_64-apple-darwin',
      binaries: [
        {
          stem: 'llama-server',
          file: 'llama-server-x86_64-apple-darwin',
          targetName: 'llama-server',
          primary: true,
        },
      ],
    };
  }
  if (platform === 'win32' && arch === 'x64') {
    return {
      triple: 'x86_64-pc-windows-msvc',
      binaries: [
        {
          stem: 'llama-server',
          file: 'llama-server-x86_64-pc-windows-msvc.exe',
          targetName: 'llama-server.exe',
          primary: true,
        },
        {
          stem: 'llama-server-cpu',
          file: 'llama-server-cpu-x86_64-pc-windows-msvc.exe',
          targetName: 'llama-server-cpu.exe',
          primary: false,
        },
      ],
    };
  }
  if (platform === 'linux' && arch === 'x64') {
    return {
      triple: 'x86_64-unknown-linux-gnu',
      binaries: [
        {
          stem: 'llama-server',
          file: 'llama-server-x86_64-unknown-linux-gnu',
          targetName: 'llama-server',
          primary: true,
        },
        {
          stem: 'llama-server-cpu',
          file: 'llama-server-cpu-x86_64-unknown-linux-gnu',
          targetName: 'llama-server-cpu',
          primary: false,
        },
      ],
    };
  }
  throw new Error(
    `Unsupported host platform/arch for bundled llama-server: ${platform}/${arch}. ` +
      'Provide a compatible binary in crates/lattice-desktop/binaries/ manually.',
  );
}

/**
 * Compute SHA-256 hex digest of a file on disk.
 * @param {string} filePath
 */
export function sha256File(filePath) {
  const hash = createHash('sha256');
  hash.update(readFileSync(filePath));
  return hash.digest('hex').toLowerCase();
}

/**
 * Decide whether `destPath` needs to be copied from `srcPath`.
 * @param {string} srcPath
 * @param {string} destPath
 */
export function needsDevSync(srcPath, destPath) {
  if (!existsSync(destPath)) return true;
  const srcStat = statSync(srcPath);
  const destStat = statSync(destPath);
  if (!destStat.isFile() || destStat.size === 0) return true;
  if (srcStat.size !== destStat.size) return true;
  return destStat.mtimeMs < srcStat.mtimeMs;
}

/**
 * Ensure `destPath` is up-to-date with `srcPath` and marked executable on Unix.
 * @param {string} srcPath
 * @param {string} destPath
 * @param {NodeJS.Platform} platform
 * @returns {boolean} true if copied, false if already current
 */
export function syncBinaryToDevTarget(srcPath, destPath, platform = process.platform) {
  if (!needsDevSync(srcPath, destPath)) {
    ensureExecutable(destPath, platform);
    return false;
  }
  mkdirSync(path.dirname(destPath), { recursive: true });
  const tempPath = `${destPath}.tmp-${process.pid}`;
  copyFileSync(srcPath, tempPath);
  ensureExecutable(tempPath, platform);
  renameSync(tempPath, destPath);
  return true;
}

/**
 * Mark a binary executable on Unix platforms (no-op on Windows).
 * @param {string} filePath
 * @param {NodeJS.Platform} platform
 */
export function ensureExecutable(filePath, platform = process.platform) {
  if (platform === 'win32') return;
  const st = statSync(filePath);
  if ((st.mode & 0o111) !== 0o111) {
    chmodSync(filePath, st.mode | 0o755);
  }
}

/**
 * Locate an existing system `llama-server` executable (e.g. Homebrew on macOS
 * or PATH) as an offline dev-only fallback.
 * @param {{ platform?: NodeJS.Platform, envPath?: string, extraCandidates?: string[] }} [opts]
 * @returns {string | null}
 */
export function findSystemLlamaServer(opts = {}) {
  const platform = opts.platform ?? process.platform;
  const exe = platform === 'win32' ? 'llama-server.exe' : 'llama-server';
  const pathDirs = (opts.envPath ?? process.env.PATH ?? '')
    .split(path.delimiter)
    .filter(Boolean);
  const candidates = [
    ...pathDirs.map((dir) => path.join(dir, exe)),
    ...(opts.extraCandidates ??
      (platform === 'darwin'
        ? ['/opt/homebrew/bin/llama-server', '/usr/local/bin/llama-server']
        : platform === 'linux'
          ? ['/usr/local/bin/llama-server', '/usr/bin/llama-server']
          : [])),
  ];

  for (const candidate of candidates) {
    try {
      const st = statSync(candidate);
      if (st.isFile() && st.size > 0) {
        return candidate;
      }
    } catch {
      // Candidate does not exist; continue.
    }
  }
  return null;
}

/**
 * Download a pinned binary asset from the GitHub release into `destPath` and
 * verify its SHA-256 digest before atomically placing it.
 * @param {{ url: string, destPath: string, expectedSha256?: string, platform?: NodeJS.Platform, fetchImpl?: typeof fetch }} params
 */
export async function downloadPinnedBinary({
  url,
  destPath,
  expectedSha256,
  platform = process.platform,
  fetchImpl = globalThis.fetch,
}) {
  mkdirSync(path.dirname(destPath), { recursive: true });
  const tempPath = `${destPath}.download-${process.pid}`;
  try {
    const response = await fetchImpl(url, { redirect: 'follow' });
    if (!response.ok || !response.body) {
      throw new Error(`HTTP ${response.status} fetching ${url}`);
    }
    const writer = createWriteStream(tempPath);
    await pipeline(Readable.fromWeb(/** @type {any} */ (response.body)), writer);

    if (expectedSha256) {
      const actual = sha256File(tempPath);
      if (actual !== expectedSha256.toLowerCase()) {
        throw new Error(
          `SHA-256 mismatch for ${path.basename(destPath)}: expected ${expectedSha256}, got ${actual}`,
        );
      }
    }
    ensureExecutable(tempPath, platform);
    renameSync(tempPath, destPath);
  } catch (err) {
    try {
      if (existsSync(tempPath)) unlinkSync(tempPath);
    } catch {
      // Ignore cleanup error.
    }
    throw err;
  }
}

/**
 * Main orchestration entry point (injectable for unit tests).
 * @param {{
 *   repoRoot?: string,
 *   platform?: NodeJS.Platform,
 *   arch?: string,
 *   syncDev?: boolean,
 *   verifyHash?: boolean,
 *   cargoTargetDir?: string,
 *   fetchImpl?: typeof fetch,
 *   findSystem?: () => string | null,
 *   logger?: Pick<Console, 'log' | 'warn' | 'error'>,
 * }} [options]
 */
export async function ensureLlamaSidecar(options = {}) {
  const repoRoot = options.repoRoot ?? DEFAULT_REPO_ROOT;
  const platform = options.platform ?? process.platform;
  const arch = options.arch ?? process.arch;
  const syncDev = options.syncDev ?? false;
  const verifyHash = options.verifyHash ?? false;
  const logger = options.logger ?? console;
  const fetchImpl = options.fetchImpl ?? globalThis.fetch;
  const findSystem = options.findSystem ?? (() => findSystemLlamaServer({ platform }));

  const lockPath = path.join(repoRoot, 'crates/lattice-desktop/scripts/llama-server.lock');
  const binariesDir = path.join(repoRoot, 'crates/lattice-desktop/binaries');
  const targetDebugDir = path.join(
    options.cargoTargetDir ?? process.env.CARGO_TARGET_DIR ?? path.join(repoRoot, 'target'),
    'debug',
  );

  const lock = parseLockFile(readFileSync(lockPath, 'utf8'));
  const host = resolveHostSpec(platform, arch);

  /** @type {Array<{ file: string, action: string, devSynced: boolean }>} */
  const results = [];

  for (const bin of host.binaries) {
    const stagedPath = path.join(binariesDir, bin.file);
    const expectedHash = lock.hashes[bin.file];
    let action = 'present';

    const alreadyValid = (() => {
      if (!existsSync(stagedPath)) return false;
      const st = statSync(stagedPath);
      if (!st.isFile() || st.size === 0) return false;
      if (verifyHash && expectedHash) {
        return sha256File(stagedPath) === expectedHash;
      }
      return true;
    })();

    if (alreadyValid) {
      ensureExecutable(stagedPath, platform);
    } else {
      const url = `https://github.com/${lock.repo}/releases/download/${lock.release}/${bin.file}`;
      logger.log(`[sidecar] Fetching ${bin.file} (${lock.release})…`);
      try {
        await downloadPinnedBinary({
          url,
          destPath: stagedPath,
          expectedSha256: expectedHash,
          platform,
          fetchImpl,
        });
        action = 'downloaded';
        logger.log(`[sidecar] Installed ${bin.file} (verified SHA-256).`);
      } catch (downloadError) {
        const systemBinary = syncDev && bin.primary ? findSystem() : null;
        if (systemBinary) {
          mkdirSync(binariesDir, { recursive: true });
          copyFileSync(systemBinary, stagedPath);
          ensureExecutable(stagedPath, platform);
          action = 'system-fallback';
          logger.warn(
            `[sidecar] Could not download pinned ${bin.file} (${downloadError instanceof Error ? downloadError.message : String(downloadError)}). ` +
              `Using system llama-server at ${systemBinary} for dev. Run \`bash crates/lattice-desktop/scripts/fetch-llama-binaries.sh\` once online to install the pinned build.`,
          );
        } else {
          const reason =
            downloadError instanceof Error ? downloadError.message : String(downloadError);
          throw new Error(
            `Missing llama-server sidecar (${bin.file}) and automatic download failed (${reason}). ` +
              'Fix: run `bash crates/lattice-desktop/scripts/fetch-llama-binaries.sh`' +
              (platform === 'darwin' ? ' or `brew install llama.cpp` for local dev.' : '.'),
          );
        }
      }
    }

    let devSynced = false;
    if (syncDev) {
      const devDest = path.join(targetDebugDir, bin.targetName);
      devSynced = syncBinaryToDevTarget(stagedPath, devDest, platform);
      if (devSynced) {
        logger.log(`[sidecar] Synced ${bin.targetName} -> ${devDest}`);
      }
    }

    results.push({ file: bin.file, action, devSynced });
  }

  return { triple: host.triple, release: lock.release, results };
}

const isCli =
  process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isCli) {
  const args = new Set(process.argv.slice(2));
  const syncDev = args.has('--sync-dev');
  const verifyHash = args.has('--verify-hash');
  try {
    await ensureLlamaSidecar({ syncDev, verifyHash });
  } catch (error) {
    console.error(`[sidecar] ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  }
}
