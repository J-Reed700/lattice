import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  utimesSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { Readable } from 'node:stream';
import { describe, it } from 'node:test';

import {
  ensureLlamaSidecar,
  needsDevSync,
  parseLockFile,
  resolveHostSpec,
  syncBinaryToDevTarget,
} from './ensure-llama-sidecar.mjs';

function makeTempRepo(binaryBytes = Buffer.from('fake-llama-binary-v1')) {
  const root = mkdtempSync(path.join(tmpdir(), 'lattice-sidecar-test-'));
  const scriptsDir = path.join(root, 'crates/lattice-desktop/scripts');
  const binariesDir = path.join(root, 'crates/lattice-desktop/binaries');
  mkdirSync(scriptsDir, { recursive: true });
  mkdirSync(binariesDir, { recursive: true });

  const digest = createHash('sha256').update(binaryBytes).digest('hex');
  writeFileSync(
    path.join(scriptsDir, 'llama-server.lock'),
    [
      'release llama/v0.7.0-r1',
      'repo J-Reed700/lattice',
      `sha256 ${digest} llama-server-aarch64-apple-darwin`,
      `sha256 ${digest} llama-server-x86_64-unknown-linux-gnu`,
      `sha256 ${digest} llama-server-cpu-x86_64-unknown-linux-gnu`,
    ].join('\n'),
  );
  return { root, binariesDir, digest, binaryBytes };
}

describe('ensure-llama-sidecar', () => {
  it('parses release, repo, and sha256 entries from llama-server.lock', () => {
    const lock = parseLockFile(`
      # comment
      release llama/v0.7.0-r1
      repo J-Reed700/lattice
      sha256 abcdef llama-server-aarch64-apple-darwin
    `);
    assert.equal(lock.release, 'llama/v0.7.0-r1');
    assert.equal(lock.repo, 'J-Reed700/lattice');
    assert.equal(lock.hashes['llama-server-aarch64-apple-darwin'], 'abcdef');
  });

  it('resolves host triples and required binaries across macOS, Windows, and Linux', () => {
    const macArm = resolveHostSpec('darwin', 'arm64');
    assert.equal(macArm.triple, 'aarch64-apple-darwin');
    assert.deepEqual(
      macArm.binaries.map((b) => [b.file, b.targetName]),
      [['llama-server-aarch64-apple-darwin', 'llama-server']],
    );

    const win = resolveHostSpec('win32', 'x64');
    assert.equal(win.triple, 'x86_64-pc-windows-msvc');
    assert.deepEqual(
      win.binaries.map((b) => [b.file, b.targetName]),
      [
        ['llama-server-x86_64-pc-windows-msvc.exe', 'llama-server.exe'],
        ['llama-server-cpu-x86_64-pc-windows-msvc.exe', 'llama-server-cpu.exe'],
      ],
    );

    const linux = resolveHostSpec('linux', 'x64');
    assert.equal(linux.triple, 'x86_64-unknown-linux-gnu');
    assert.equal(linux.binaries.length, 2);
  });

  it('is an instant no-op when the sidecar is already present and synced, and re-syncs when newer', () => {
    const { root, binariesDir, binaryBytes } = makeTempRepo();
    try {
      const src = path.join(binariesDir, 'llama-server-aarch64-apple-darwin');
      const dest = path.join(root, 'target/debug/llama-server');
      writeFileSync(src, binaryBytes);

      assert.equal(needsDevSync(src, dest), true);
      assert.equal(syncBinaryToDevTarget(src, dest, 'darwin'), true);
      assert.equal(needsDevSync(src, dest), false);
      assert.equal(syncBinaryToDevTarget(src, dest, 'darwin'), false);

      // Update source mtime into the future -> triggers sync cleanly.
      const future = new Date(Date.now() + 5_000);
      utimesSync(src, future, future);
      assert.equal(needsDevSync(src, dest), true);
      assert.equal(syncBinaryToDevTarget(src, dest, 'darwin'), true);
      assert.equal(statSync(dest).mode & 0o111, 0o111);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it('downloads and verifies the pinned binary on a fresh clone and syncs target/debug', async () => {
    const { root, binariesDir, binaryBytes } = makeTempRepo();
    const fetchedUrls = [];
    const fakeFetch = async (url) => {
      fetchedUrls.push(url);
      return {
        ok: true,
        status: 200,
        body: Readable.toWeb(Readable.from([binaryBytes])),
      };
    };

    try {
      const outcome = await ensureLlamaSidecar({
        repoRoot: root,
        platform: 'darwin',
        arch: 'arm64',
        syncDev: true,
        fetchImpl: /** @type {any} */ (fakeFetch),
        findSystem: () => null,
        logger: { log: () => {}, warn: () => {}, error: () => {} },
      });

      assert.equal(outcome.triple, 'aarch64-apple-darwin');
      assert.equal(outcome.results[0].action, 'downloaded');
      assert.equal(outcome.results[0].devSynced, true);
      assert.equal(
        fetchedUrls[0],
        'https://github.com/J-Reed700/lattice/releases/download/llama/v0.7.0-r1/llama-server-aarch64-apple-darwin',
      );
      assert.equal(
        existsSync(path.join(binariesDir, 'llama-server-aarch64-apple-darwin')),
        true,
      );
      assert.deepEqual(
        readFileSync(path.join(root, 'target/debug/llama-server')),
        binaryBytes,
      );

      // Second run is a pure no-op (zero network fetches, zero copies).
      const second = await ensureLlamaSidecar({
        repoRoot: root,
        platform: 'darwin',
        arch: 'arm64',
        syncDev: true,
        fetchImpl: /** @type {any} */ (() => {
          throw new Error('must not fetch when already present');
        }),
        findSystem: () => null,
        logger: { log: () => {}, warn: () => {}, error: () => {} },
      });
      assert.equal(second.results[0].action, 'present');
      assert.equal(second.results[0].devSynced, false);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it('falls back to a system llama-server in dev mode when offline, or prints an actionable fix', async () => {
    const { root } = makeTempRepo();
    const systemBin = path.join(root, 'brew-llama-server');
    writeFileSync(systemBin, Buffer.from('homebrew-llama-server'));
    chmodSync(systemBin, 0o755);

    const warnings = [];
    try {
      const outcome = await ensureLlamaSidecar({
        repoRoot: root,
        platform: 'darwin',
        arch: 'arm64',
        syncDev: true,
        fetchImpl: /** @type {any} */ (async () => {
          throw new Error('offline');
        }),
        findSystem: () => systemBin,
        logger: { log: () => {}, warn: (msg) => warnings.push(msg), error: () => {} },
      });

      assert.equal(outcome.results[0].action, 'system-fallback');
      assert.equal(outcome.results[0].devSynced, true);
      assert.match(warnings[0], /Using system llama-server/);

      // Without system fallback and offline, fails with an actionable 1-line fix.
      const { root: offlineRoot } = makeTempRepo();
      try {
        await assert.rejects(
          () =>
            ensureLlamaSidecar({
              repoRoot: offlineRoot,
              platform: 'darwin',
              arch: 'arm64',
              syncDev: true,
              fetchImpl: /** @type {any} */ (async () => {
                throw new Error('ENOTFOUND');
              }),
              findSystem: () => null,
              logger: { log: () => {}, warn: () => {}, error: () => {} },
            }),
          /fetch-llama-binaries\.sh/,
        );
      } finally {
        rmSync(offlineRoot, { recursive: true, force: true });
      }
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});
