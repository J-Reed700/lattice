import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';

import { describe, expect, it } from 'vitest';

/**
 * The file editor is used by Explorer and Review and imports neither. A folder
 * boundary that only a lint rule keeps is one a lint run on a slow machine can
 * skip, so this reads the sources to check that the rule is still written down
 * and that what it guards is still true.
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

describe('the folders that the file editor sits between', () => {
  it('imports neither Explorer nor Review', () => {
    expect(reaching('file-edit', /(^|\/)(explorer|git-review)(\/|$)/)).toEqual([]);
  });

  it('Explorer reaches it through its index file only', () => {
    const reached = reaching('explorer', /(^|\/)file-edit(\/|$)/);
    expect(reached.filter((found) => !found.endsWith(' imports @/features/file-edit'))).toEqual([]);
    // The test would pass for the wrong reason if nothing reached it at all.
    expect(reached.length).toBeGreaterThan(0);
  });

  it('Review reaches it through its index file only', () => {
    expect(reaching('git-review', /(^|\/)file-edit(\/|$)/).filter((found) => !found.endsWith(' imports @/features/file-edit'))).toEqual([]);
  });

  it('the index offers what the screens need', () => {
    const surface = readFileSync(join(FEATURES, 'file-edit', 'index.ts'), 'utf8');
    for (const name of [
      'useFileForEdit',
      'useFileBuffer',
      'useSaveFile',
      'useDirtyPaths',
      'useUnsavedGuard',
      'editingExtension',
      'EditToggle',
      'FileEditDialogs',
      'replaceLines',
    ]) {
      expect(surface).toContain(name);
    }
  });
});

describe('the lint rule that keeps them so', () => {
  const config = readFileSync(join(ROOT, 'eslint.config.js'), 'utf8');

  it('closes the file editor to every other feature, the screens that use it among them', () => {
    expect(config).toMatch(
      /target:\s*'\.\/src\/features\/file-edit',\s*from:\s*'\.\/src\/features',\s*except:\s*\['\.\/file-edit'\]/,
    );
  });

  it('opens Explorer and Review to the index file alone', () => {
    expect(config).toMatch(
      /target:\s*\['\.\/src\/features\/explorer',\s*'\.\/src\/features\/git-review'\],\s*from:\s*'\.\/src\/features\/file-edit',\s*except:\s*\['\.\/index\.ts'\]/,
    );
  });
});
