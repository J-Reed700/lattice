// Installs the pinned llama-server sidecar before a Tauri dev run or build when
// this machine's copy is missing or out of date.
//
// The binaries are not committed, so a pull that moves
// crates/lattice-desktop/scripts/llama-server.lock (a new release, a renamed
// file) leaves the old ones behind and build.rs refuses to build. This brings
// them up to date first. build.rs still has the final say: this only runs the
// fetch script, which installs nothing whose hash the lock does not pin.
//
// When this machine's files already match, nothing else runs: no bash, no
// python, no network.

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { accessSync, constants, existsSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ALLOW_UNPINNED_ENV = 'LATTICE_ALLOW_UNPINNED_SIDECAR';
const TRIPLES = {
  'darwin-arm64': 'aarch64-apple-darwin',
  'darwin-x64': 'x86_64-apple-darwin',
  'linux-x64': 'x86_64-unknown-linux-gnu',
  'win32-x64': 'x86_64-pc-windows-msvc',
};

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const crate = path.join(root, 'crates', 'lattice-desktop');
const fetchScript = 'crates/lattice-desktop/scripts/fetch-llama-binaries.sh';

function isCurrent({ hash, file }) {
  const installed = path.join(crate, 'binaries', file);
  try {
    if (!statSync(installed).isFile()) return false;
    if (process.platform !== 'win32') accessSync(installed, constants.X_OK);
    return createHash('sha256').update(readFileSync(installed)).digest('hex') === hash;
  } catch {
    return false;
  }
}

function findBash() {
  if (process.platform !== 'win32') return 'bash';
  // A bare `bash` on Windows can be WSL's, which sees another filesystem.
  const candidates = [
    path.join(process.env.ProgramFiles || 'C:\\Program Files', 'Git', 'bin', 'bash.exe'),
    process.env['ProgramFiles(x86)'] && path.join(process.env['ProgramFiles(x86)'], 'Git', 'bin', 'bash.exe'),
    process.env.LOCALAPPDATA && path.join(process.env.LOCALAPPDATA, 'Programs', 'Git', 'bin', 'bash.exe'),
  ].filter(Boolean);
  return candidates.find(candidate => existsSync(candidate)) || 'bash';
}

function ensureSidecar() {
  // A hand-built sidecar never matches the lock; fetching would delete it.
  if (process.env[ALLOW_UNPINNED_ENV] === '1') return 0;

  const triple = TRIPLES[`${process.platform}-${process.arch}`];
  const stale = readFileSync(path.join(crate, 'scripts', 'llama-server.lock'), 'utf8')
    .split(/\r?\n/)
    .map(line => line.trim().split(/\s+/))
    .filter(([key, , file]) => key === 'sha256' && triple && file?.replace(/\.exe$/, '').endsWith(`-${triple}`))
    .map(([, hash, file]) => ({ hash, file }))
    .filter(pin => !isCurrent(pin));
  if (stale.length === 0) return 0;

  console.log(`Installing the pinned llama-server sidecar (missing or out of date: ${stale.map(pin => pin.file).join(', ')})`);
  const result = spawnSync(findBash(), [fetchScript, '--no-run'], { cwd: root, stdio: 'inherit' });
  if (result.status === 0) return 0;

  console.error(
    `error: could not install the llama-server sidecar${result.error ? ` (${result.error.message})` : ''}, and the app cannot be built without it.\n` +
      `Try: bash ${fetchScript}\n` +
      `To run a debug build with your own sidecar instead, set ${ALLOW_UNPINNED_ENV}=1.`,
  );
  return 1;
}

process.exitCode = ensureSidecar();
