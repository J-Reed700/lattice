import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';

import { describe, expect, it } from 'vitest';

/**
 * Review embeds Chat and reads Explorer, never the other way round, and a
 * folder boundary that only a lint rule keeps is one a lint run on a slow
 * machine can skip. The rule lives in `eslint.config.js`
 * (`import/no-restricted-paths`); this reads the sources to check that the
 * rule is still written down and that what it guards is still true.
 */

// Vitest runs from the repository root, where eslint.config.js lives.
const ROOT = process.cwd();
const FEATURES = join(ROOT, 'src', 'features');

function sourcesUnder(directory: string): string[] {
  return readdirSync(directory).flatMap((name) => {
    const path = join(directory, name);
    if (statSync(path).isDirectory()) return name === '__tests__' ? [] : sourcesUnder(path);
    return /\.(ts|tsx)$/.test(name) && !/\.test\.(ts|tsx)$/.test(name) ? [path] : [];
  });
}

/** Every module a file imports, re-exports or loads lazily, as written. */
function importsOf(path: string): string[] {
  return [...readFileSync(path, 'utf8').matchAll(/\b(?:from|import)\s*\(?\s*['"]([^'"]+)['"]/g)].map((match) => match[1] ?? '');
}

const reaching = (feature: string, pattern: RegExp) =>
  sourcesUnder(join(FEATURES, feature)).flatMap((file) =>
    importsOf(file)
      .filter((specifier) => pattern.test(specifier))
      .map((specifier) => `${relative(ROOT, file)} imports ${specifier}`),
  );

describe('the folders that Review sits between', () => {
  it('Chat does not import Review: it reads the review thread host', () => {
    expect(reaching('chat', /git-review/)).toEqual([]);
  });

  it('Explorer does not import Review: a button there navigates to /review', () => {
    expect(reaching('explorer', /git-review/)).toEqual([]);
  });

  it('Review reaches Explorer through its public surface only', () => {
    const reached = reaching('git-review', /(^|\/)explorer(\/|$)/);
    expect(reached.filter((found) => !found.endsWith(' imports @/features/explorer'))).toEqual([]);
    // The test would pass for the wrong reason if nothing reached Explorer at all.
    expect(reached.length).toBeGreaterThan(0);
  });

  it('Review still reaches the one Explorer hook it needs, from that surface', () => {
    const surface = readFileSync(join(FEATURES, 'explorer', 'index.ts'), 'utf8');
    expect(surface).toContain('useExplorerIndexCommands');
    expect(surface).toContain('useExplorerFolders');
  });
});

describe('the lint rule that keeps them so', () => {
  const config = readFileSync(join(ROOT, 'eslint.config.js'), 'utf8');
  const zone = (target: string, from: string) =>
    new RegExp(`target:\\s*'\\./src/features/${target}',\\s*from:\\s*'\\./src/features/${from}'`);

  it('closes Chat to Review, and Explorer to Review', () => {
    expect(config).toMatch(zone('chat', 'git-review'));
    expect(config).toMatch(zone('explorer', 'git-review'));
  });

  it('opens Review to Explorer\'s index file alone', () => {
    expect(config).toMatch(/target:\s*'\.\/src\/features\/git-review',\s*from:\s*'\.\/src\/features\/explorer',\s*except:\s*\['\.\/index\.ts'\]/);
  });
});
