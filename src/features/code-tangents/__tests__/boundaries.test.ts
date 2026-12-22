import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';

import { describe, expect, it } from 'vitest';

import { featureLine } from '@/tests/featureLayers';

/**
 * A tangent on code is used by Explorer and Review and builds on Chat, never
 * the other way round. A folder boundary that only a lint rule keeps is one a
 * lint run on a slow machine can skip, so this reads the sources to check that
 * the rule is still written down and that what it guards is still true.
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

describe('the folders that tangents on code sit between', () => {
  it('Chat does not import code tangents: they embed Chat', () => {
    expect(reaching('chat', /code-tangents/)).toEqual([]);
  });

  it('code tangents import neither Explorer nor Review', () => {
    expect(reaching('code-tangents', /(^|\/)(explorer|git-review)(\/|$)/)).toEqual([]);
  });

  it('Explorer reaches code tangents through their index file only', () => {
    const reached = reaching('explorer', /(^|\/)code-tangents(\/|$)/);
    expect(reached.filter((found) => !found.endsWith(' imports @/features/code-tangents'))).toEqual([]);
    // The test would pass for the wrong reason if nothing reached them at all.
    expect(reached.length).toBeGreaterThan(0);
  });

  it('Review reaches code tangents through their index file only', () => {
    expect(reaching('git-review', /(^|\/)code-tangents(\/|$)/).filter((found) => !found.endsWith(' imports @/features/code-tangents'))).toEqual([]);
  });

  it('code tangents reach Chat through its index file only', () => {
    const reached = reaching('code-tangents', /(^|\/)chat(\/|$)/);
    expect(reached.filter((found) => !found.endsWith(' imports @/features/chat'))).toEqual([]);
    expect(reached.length).toBeGreaterThan(0);
  });

  it('the index offers what the screens need', () => {
    const surface = readFileSync(join(FEATURES, 'code-tangents', 'index.ts'), 'utf8');
    for (const name of ['useCodeTangents', 'useAskCodeTangent', 'CodeTangentCard', 'AskTangentPopover', 'useCodeTangentSurface']) {
      expect(surface).toContain(name);
    }
  });
});

describe('the lint rule that keeps them so', () => {
  const config = readFileSync(join(ROOT, 'eslint.config.js'), 'utf8');

  it('closes Chat to code tangents', () => {
    expect(featureLine('chat')).toBeLessThan(featureLine('code-tangents'));
  });

  it('closes code tangents to the screens that use them', () => {
    expect(featureLine('code-tangents')).toBeLessThan(featureLine('explorer'));
    expect(featureLine('code-tangents')).toBeLessThan(featureLine('git-review'));
  });

  it('turns the order into lint rules', () => {
    expect(config).toContain('zones: [...FEATURE_LAYER_ZONES, ...IMPORT_ZONES]');
  });

  it('opens Explorer and Review to the index file alone', () => {
    expect(config).toMatch(
      /target:\s*\['\.\/src\/features\/explorer',\s*'\.\/src\/features\/git-review'\],\s*from:\s*'\.\/src\/features\/code-tangents',\s*except:\s*\['\.\/index\.ts'\]/,
    );
    expect(config).toMatch(/target:\s*'\.\/src\/features\/code-tangents',\s*from:\s*'\.\/src\/features\/chat',\s*except:\s*\['\.\/index\.ts'\]/);
  });
});
