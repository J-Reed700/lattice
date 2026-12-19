// Long-running memory soak of the packaged desktop candidate.
//
// Builds on native.test.mjs's harness: the same candidate (unique identifier,
// isolated library via LATTICE_HOME), the same WebDriver attach. It drives a
// mixed workload for SOAK_MINUTES (route changes, Explorer folder indexing,
// search and file reads, library indexing and search, index close/reopen) and
// samples resident memory each cycle: the app's process tree (sidecars
// included) and, on macOS, the WebKit processes that appeared with it, which
// are not its descendants. Reports the trend after warm-up without judging it;
// it fails only when the workload cannot start or the app does not close cleanly.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { closeSync, openSync } from 'node:fs';
import { cp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';
import { remote } from 'webdriverio';
import { listProcesses, sampleProcessTree, scanNativeLeaks } from './resources.mjs';

const minutes = Number(process.env.SOAK_MINUTES ?? 60);
assert.ok(Number.isFinite(minutes) && minutes > 0, `SOAK_MINUTES must be a positive number of minutes, not ${process.env.SOAK_MINUTES}`);
const output = path.resolve('e2e-results/desktop');
const reports = path.join(output, 'soak', String(Date.now()));
const manifest = JSON.parse(await readFile(path.join(output, 'manifest.json'), 'utf8'));
const scratchHome = path.join(output, 'lattice-home');
const explorerRoot = path.resolve(process.env.SOAK_EXPLORER_ROOT ?? 'crates');
// Library indexing only reads inside allowed roots; the app's data folder is
// one, so the corpus is copied there once the app has created it.
const librarySource = path.resolve(process.env.SOAK_LIBRARY_ROOT ?? 'docs');
const routes = ['/home', '/search', '/files', '/chat', '/ingest', '/journals', '/daily', '/references',
  '/explorer', '/studio', '/review', '/compare', '/settings'];
const queries = ['index', 'error', 'async fn', 'settings', 'migration', 'retrieval', 'citation', 'shutdown',
  'cancel', 'embedding', 'passage', 'review', 'lesson', 'tokio::spawn', 'sqlite', 'unicode'];

let app;
let browser;

async function invoke(command, args = {}) {
  const response = await browser.execute(async (command, args) => {
    try {
      return { ok: true, value: await window.__TAURI__.core.invoke(command, args) };
    } catch (error) {
      return { ok: false, failure: error };
    }
  }, command, args);
  assert.equal(response.ok, true, `${command}: ${JSON.stringify(response.failure)}`);
  return response.value;
}

async function launch() {
  if (process.platform === 'darwin') {
    const session = execFileSync('/usr/sbin/ioreg', ['-n', 'Root', '-d1', '-l'], { encoding: 'utf8', timeout: 10_000 });
    assert.equal(/"CGSSessionScreenIsLocked"\s*=\s*Yes/.test(session), false,
      'A soak needs an unlocked macOS desktop; a locked one pauses the WebKit views it measures');
  }
  const socket = net.createServer();
  await new Promise(resolve => socket.listen(0, '127.0.0.1', resolve));
  const port = socket.address().port;
  await new Promise(resolve => socket.close(resolve));
  const log = openSync(path.join(reports, 'app.log'), 'w');
  app = spawn(manifest.binary, [], {
    cwd: path.dirname(manifest.binary),
    env: { ...process.env, TAURI_WEBDRIVER_PORT: String(port), LATTICE_HOME: scratchHome,
      // Stack logging costs memory of its own, so a soak keeps it off unless
      // asked; `leaks` still finds unreachable blocks without it.
      ...(process.platform === 'darwin' && process.env.SOAK_MALLOC_STACKS === '1'
        ? { MallocStackLogging: '1' } : {}) },
    stdio: ['ignore', log, log],
  });
  closeSync(log);
  let spawnError;
  app.on('error', error => { spawnError = error; });
  const deadline = Date.now() + 90_000;
  for (;;) {
    if (spawnError) throw spawnError;
    assert.equal(app.exitCode, null, 'Native app exited before WebDriver became ready');
    try {
      if ((await fetch(`http://127.0.0.1:${port}/status`, { signal: AbortSignal.timeout(1000) })).ok) break;
    } catch { /* not bound yet */ }
    assert.ok(Date.now() < deadline, 'Native startup timed out');
    await delay(100);
  }
  for (const attachDeadline = Date.now() + 90_000; ;) {
    try {
      browser = await remote({
        hostname: '127.0.0.1', port, logLevel: 'error', connectionRetryCount: 0,
        connectionRetryTimeout: 180_000,
        capabilities: { browserName: 'wry', 'wdio:tauriServiceOptions': { windowLabel: 'main' } },
      });
      break;
    } catch (error) {
      assert.equal(app.exitCode, null, `Native app exited while WebDriver was attaching: ${error}`);
      if (!/No window could be found/.test(String(error)) || Date.now() > attachDeadline) throw error;
      await delay(1000);
    }
  }
  await browser.setTimeout({ script: 170_000, implicit: 0 });
  await browser.waitUntil(async () => browser.execute(() => Boolean(window.__TAURI__?.core)), { timeout: 30_000 });
  assert.equal(await invoke('plugin:app|identifier'), manifest.identifier);
}

async function navigate(route) {
  await browser.execute(route => {
    window.history.pushState({}, '', route);
    window.dispatchEvent(new PopStateEvent('popstate', { state: {} }));
  }, route);
  await delay(400);
}

// macOS WebKit content, GPU and networking processes are XPC services, not
// children of the app; the ones that appeared with it belong to it.
const webkitName = /com\.apple\.WebKit\.(WebContent|GPU|Networking)/;
async function webkitProcesses() {
  return (await listProcesses()).filter(row => webkitName.test(row.name));
}

function slopeMbPerHour(samples, key) {
  const xs = samples.map(sample => sample.elapsedMs / 3_600_000);
  const ys = samples.map(sample => sample[key] / 1_048_576);
  const n = xs.length;
  const mx = xs.reduce((a, b) => a + b, 0) / n;
  const my = ys.reduce((a, b) => a + b, 0) / n;
  const num = xs.reduce((sum, x, i) => sum + (x - mx) * (ys[i] - my), 0);
  const den = xs.reduce((sum, x) => sum + (x - mx) ** 2, 0);
  return den === 0 ? 0 : num / den;
}

test(`desktop memory soak (${minutes} min)`, { timeout: (minutes + 20) * 60_000 }, async () => {
  await mkdir(reports, { recursive: true });
  const dataRoot = process.platform === 'darwin' ? path.join(os.homedir(), 'Library/Application Support')
    : process.platform === 'win32' ? process.env.APPDATA
      : process.env.XDG_DATA_HOME || path.join(os.homedir(), '.local/share');
  assert.match(manifest.identifier, /^tech\.lattice\.compatibility\./, 'Soak only a test candidate, never the real app');
  // Each soak starts from an empty library. The last run's reports stay in
  // their own folder; its data (the model included) is not kept.
  for (const folder of [path.join(dataRoot, manifest.identifier), scratchHome]) {
    await rm(folder, { recursive: true, force: true });
  }

  const webkitBefore = new Set((await webkitProcesses()).map(row => row.pid));
  await launch();
  let webkit = [];
  try {
    const skip = await browser.$('button=Not now');
    await skip.waitForDisplayed({ timeout: 60_000 });
    // The page has drawn, so its WebKit processes are running. Taken now,
    // before the model download, so another app's WebKit processes that start
    // meanwhile are not counted as Lattice's.
    webkit = (await webkitProcesses()).filter(row => !webkitBefore.has(row.pid)).map(row => row.pid);
    await skip.click();

    // The reads cycle over a sample of the tree near its root. These bounds
    // choose which files the workload re-reads; they cap nothing the app does:
    // explorer_index_open below indexes the whole root.
    const sampleDepth = 3;
    const sampleFiles = 400;
    const files = [];
    const walk = async (relative, depth) => {
      const listing = await invoke('plugin:explorer|explorer_list_dir', { root: explorerRoot, path: relative });
      for (const entry of listing.entries ?? []) {
        if (entry.isDir || entry.kind === 'directory') {
          if (depth < sampleDepth) await walk(entry.path, depth + 1);
        } else if (files.length < sampleFiles) files.push(entry.path);
      }
    };
    await walk('', 0);
    assert.ok(files.length > 0, 'The Explorer corpus listed no files');

    const opened = await invoke('plugin:explorer|explorer_index_open', { root: explorerRoot });
    const libraryRoot = path.join(dataRoot, manifest.identifier, 'soak-library');
    await cp(librarySource, libraryRoot, { recursive: true });
    // Library indexing, search and the Explorer's semantic index all need an
    // embedding model, as a user's library has after first-run setup. Install
    // the default one the way the Set up AI dialog does, then retry indexing
    // until the model is ready. SOAK_NO_MODEL=1 soaks without it.
    let libraryIndexing = 'skipped: SOAK_NO_MODEL';
    const modelStarted = Date.now();
    if (process.env.SOAK_NO_MODEL !== '1') {
      // A user retries a failed download; so does the soak, noting each failure.
      for (let attempt = 1; ; attempt++) {
        const failed = await invoke('plugin:model|download_default_embedding_model')
          .then(() => null, error => String(error.message ?? error).slice(0, 300));
        if (failed === null) break;
        console.log(`[soak] embedding download attempt ${attempt} failed: ${failed}`);
        assert.ok(attempt < 3, `The embedding model download failed ${attempt} times`);
        await delay(10_000);
      }
      for (;;) {
        // index_directory answers when the folder is done, so start it in the
        // page as the UI does and only wait to see whether the model was ready.
        await browser.execute(root => {
          window.__soakIndex = { state: 'running' };
          window.__TAURI__.core.invoke('plugin:file|index_directory', { path: root, recursive: true, spaceId: null })
            .then(() => { window.__soakIndex = { state: 'done', at: Date.now() }; },
              error => { window.__soakIndex = { state: 'failed', error: JSON.stringify(error) }; });
        }, libraryRoot);
        await delay(3000);
        // The WebDriver bridge can surface the page's rejected invoke as this
        // call's own error; either way it is the indexing answer.
        const early = await browser.execute(() => window.__soakIndex)
          .catch(error => ({ state: 'failed', error: String(error.message ?? error) }));
        const attemptIndex = early.state === 'failed' ? early.error : null;
        if (attemptIndex === null) { libraryIndexing = 'started'; break; }
        assert.match(attemptIndex, /not ready|not installed|SERVICE_NOT_AVAILABLE|EMBEDDING_ERROR/, attemptIndex);
        assert.ok(Date.now() - modelStarted < 20 * 60_000, `The embedding model was not ready in 20 minutes: ${attemptIndex}`);
        await delay(5000);
      }
      console.log(`[soak] embedding model ready and library indexing started after ${Math.round((Date.now() - modelStarted) / 1000)}s`);
    }

    const leaksBaseline = process.env.LATTICE_NATIVE_LEAK_SCAN === '1' ? await scanNativeLeaks(app.pid) : null;
    if (leaksBaseline) await writeFile(path.join(reports, 'leaks-baseline.txt'), leaksBaseline.output ?? '');

    const samples = [];
    const failures = [];
    const latency = {};
    const started = Date.now();
    for (let cycle = 0; Date.now() - started < minutes * 60_000; cycle++) {
      const pick = list => list[(cycle * 7) % list.length];
      const attempt = async (label, action) => {
        const begun = Date.now();
        try { await action(); } catch (error) { failures.push({ cycle, label, error: String(error).slice(0, 300) }); }
        (latency[label] ??= []).push(Date.now() - begun);
      };
      await attempt('navigate', () => navigate(routes[cycle % routes.length]));
      await attempt('explorer_search', () => invoke('plugin:explorer|explorer_search',
        { root: explorerRoot, query: pick(queries), regex: false, pathPrefix: null, maxResults: 200 }));
      for (let read = 0; read < 5; read++) {
        await attempt('explorer_read_file', () => invoke('plugin:explorer|explorer_read_file',
          { root: explorerRoot, path: files[(cycle * 5 + read) % files.length] }));
      }
      await attempt('search_fast', () => invoke('plugin:search|search_fast', { query: pick(queries), limit: 20 }));
      await attempt('hybrid_search', () => invoke('plugin:search|hybrid_search',
        { args: { query: pick(queries), limit: 20, search_mode: 'hybrid' } }));
      if (cycle % 10 === 9) {
        await attempt('explorer_index_reopen', async () => {
          await invoke('plugin:explorer|explorer_index_close');
          await invoke('plugin:explorer|explorer_index_open', { root: explorerRoot });
        });
      }
      const tree = await sampleProcessTree(app.pid);
      const live = await webkitProcesses();
      const webkitBytes = live.filter(row => webkit.includes(row.pid)).reduce((sum, row) => sum + row.bytes, 0);
      const page = await browser.execute(() => ({ domNodes: document.querySelectorAll('*').length,
        library: window.__soakIndex?.state ?? null }))
        .catch(error => {
          failures.push({ cycle, label: 'sample_page', error: String(error).slice(0, 300) });
          return { domNodes: samples.at(-1)?.domNodes ?? 0, library: 'error' };
        });
      const index = await invoke('plugin:explorer|explorer_index_status', { root: explorerRoot }).catch(() => null);
      samples.push({
        cycle, elapsedMs: Date.now() - started, treeBytes: tree.residentBytes, webkitBytes,
        totalBytes: tree.residentBytes + webkitBytes, processes: tree.processes.length, domNodes: page.domNodes,
        indexState: index?.state ?? null, library: page.library, passagesTotal: index?.passagesTotal ?? null,
        passagesEmbedded: index?.passagesEmbedded ?? null,
        children: tree.processes.map(row => `${row.name}:${Math.round(row.bytes / 1_048_576)}`).join(' '),
      });
      if (cycle % 20 === 0) {
        const last = samples.at(-1);
        console.log(`[soak] ${Math.round(last.elapsedMs / 60_000)}m cycle ${cycle}: tree ${Math.round(last.treeBytes / 1_048_576)} MB, `
          + `webkit ${Math.round(last.webkitBytes / 1_048_576)} MB, dom ${last.domNodes}, index ${last.indexState} `
          + `${last.passagesEmbedded}/${last.passagesTotal}, library ${last.library}, procs ${last.processes}, failures ${failures.length}`);
        await writeFile(path.join(reports, 'samples.json'), JSON.stringify({ samples, failures }, null, 1));
      }
      await delay(1000);
    }

    const leaksEnd = process.env.LATTICE_NATIVE_LEAK_SCAN === '1' ? await scanNativeLeaks(app.pid) : null;
    if (leaksEnd) await writeFile(path.join(reports, 'leaks-end.txt'), leaksEnd.output ?? '');

    // After warm-up; a run too short to have any falls back to every sample.
    const afterWarmUp = samples.filter(sample => sample.elapsedMs > minutes * 60_000 * 0.15);
    const settled = afterWarmUp.length > 0 ? afterWarmUp : samples;
    const mean = (rows, key) => rows.reduce((sum, row) => sum + row[key], 0) / rows.length;
    const edge = Math.max(5, Math.floor(settled.length / 10));
    const summary = {
      minutes, cycles: samples.length, explorerRoot, librarySource, explorerFiles: files.length,
      indexAtOpen: opened?.state, libraryIndexing, webkitPids: webkit, failures: failures.length,
      failureLabels: [...new Set(failures.map(failure => failure.label))],
    };
    for (const key of ['treeBytes', 'webkitBytes', 'totalBytes']) {
      summary[key] = {
        settledStartMb: mean(settled.slice(0, edge), key) / 1_048_576,
        settledEndMb: mean(settled.slice(-edge), key) / 1_048_576,
        peakMb: Math.max(...samples.map(sample => sample[key])) / 1_048_576,
        slopeMbPerHour: slopeMbPerHour(settled, key),
      };
    }
    summary.domNodes = { min: Math.min(...settled.map(s => s.domNodes)), max: Math.max(...settled.map(s => s.domNodes)) };
    summary.latencyMs = Object.fromEntries(Object.entries(latency).map(([label, values]) => {
      const sorted = [...values].sort((a, b) => a - b);
      return [label, { n: sorted.length, p50: sorted[Math.floor(sorted.length / 2)], p95: sorted[Math.floor(sorted.length * 0.95)], max: sorted.at(-1) }];
    }));
    summary.libraryIndex = await browser.execute(() => window.__soakIndex ?? null);
    summary.processes = { start: settled[0]?.processes, end: settled.at(-1)?.processes };
    await writeFile(path.join(reports, 'samples.json'), JSON.stringify({ summary, samples, failures }, null, 1));
    await writeFile(path.join(reports, 'samples.tsv'), ['elapsed_min\ttree_mb\twebkit_mb\tdom\tindex\tembedded',
      ...samples.map(s => [(s.elapsedMs / 60_000).toFixed(2), (s.treeBytes / 1_048_576).toFixed(1),
        (s.webkitBytes / 1_048_576).toFixed(1), s.domNodes, s.indexState, s.passagesEmbedded].join('\t'))].join('\n'));
    console.log(`[soak] summary ${JSON.stringify(summary, null, 1)}`);
    console.log(`[soak] reports in ${reports}`);

    // A long session must still close cleanly, without the forced exit that
    // shutdown falls back to.
    await browser.execute(() => { setTimeout(() => window.__TAURI__.window.getCurrentWindow().close(), 20); }).catch(() => {});
    const closeDeadline = Date.now() + 60_000;
    while (app.exitCode === null && app.signalCode === null && Date.now() < closeDeadline) await delay(200);
    const forced = (await readFile(path.join(reports, 'app.log'), 'utf8'))
      .match(/Graceful shutdown timed out|Database close timed out|forcing exit/i)?.[0] ?? null;
    summary.close = { exitCode: app.exitCode, signal: app.signalCode, forced };
    await writeFile(path.join(reports, 'samples.json'), JSON.stringify({ summary, samples, failures }, null, 1));
    console.log(`[soak] close ${JSON.stringify(summary.close)}`);
    assert.equal(app.exitCode, 0, `A long session must close cleanly: ${JSON.stringify(summary.close)}`);
    assert.equal(forced, null, `Shutdown was forced: ${forced}`);
  } finally {
    if (app && app.exitCode === null && app.signalCode === null) {
      app.kill();
      await delay(3000);
      if (app.exitCode === null && app.signalCode === null) app.kill('SIGKILL');
    }
  }
});
