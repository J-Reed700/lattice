#!/usr/bin/env node
import { gzipSync } from 'node:zlib';
import { readFileSync, statSync } from 'node:fs';
import { resolve, join } from 'node:path';
import process from 'node:process';

const outDir = resolve(process.argv[2] ?? 'dist');
const maxBytes = Number(process.env.INITIAL_JS_BUDGET_BYTES ?? 650_000);
const manifest = JSON.parse(readFileSync(join(outDir, '.vite/manifest.json'), 'utf8'));
if (!manifest['index.html']) throw new Error(`No index.html entry in ${outDir}/.vite/manifest.json`);

const visited = new Set();
function visit(key) {
  if (visited.has(key)) return;
  const entry = manifest[key];
  if (!entry) throw new Error(`Missing manifest entry: ${key}`);
  visited.add(key);
  for (const imported of entry.imports ?? []) visit(imported);
}
visit('index.html');

const chunks = [...visited]
  .map((key) => manifest[key].file)
  .filter((file) => file.endsWith('.js'))
  .map((file) => {
    const fullPath = join(outDir, file);
    const bytes = statSync(fullPath).size;
    const gzipBytes = gzipSync(readFileSync(fullPath)).byteLength;
    return { file, bytes, gzipBytes };
  })
  .sort((a, b) => b.bytes - a.bytes);

const totalBytes = chunks.reduce((total, chunk) => total + chunk.bytes, 0);
const gzipBytes = chunks.reduce((total, chunk) => total + chunk.gzipBytes, 0);
const budgetPct = ((totalBytes / maxBytes) * 100).toFixed(1);

process.stdout.write(
  `Initial route JavaScript: ${totalBytes.toLocaleString()} / ${maxBytes.toLocaleString()} bytes (${budgetPct}% of budget, ${gzipBytes.toLocaleString()} gzip), ${chunks.length} files\n`,
);

const topChunks = chunks.slice(0, 10);
for (const chunk of topChunks) {
  process.stdout.write(
    `  ${chunk.bytes.toLocaleString().padStart(9)} B (${chunk.gzipBytes.toLocaleString().padStart(7)} B gzip)  ${chunk.file}\n`,
  );
}
if (chunks.length > topChunks.length) {
  const restBytes = chunks.slice(topChunks.length).reduce((sum, c) => sum + c.bytes, 0);
  process.stdout.write(
    `  ${restBytes.toLocaleString().padStart(9)} B                    (${chunks.length - topChunks.length} smaller chunks)\n`,
  );
}

if (totalBytes > maxBytes) {
  process.stderr.write(`Initial JavaScript exceeds the ${maxBytes.toLocaleString()} byte budget.\n`);
  process.exitCode = 1;
}
