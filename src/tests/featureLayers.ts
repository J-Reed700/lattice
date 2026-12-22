import { readFileSync } from 'node:fs';
import { join } from 'node:path';

/**
 * Which line of FEATURE_LAYERS in eslint.config.js names a feature. A feature
 * may import only from features on earlier lines, so `a` cannot import `b` when
 * `featureLine(a) <= featureLine(b)`.
 */
export function featureLine(feature: string): number {
  // Vitest runs from the repository root, where eslint.config.js lives.
  const config = readFileSync(join(process.cwd(), 'eslint.config.js'), 'utf8');
  const layers = /const FEATURE_LAYERS = \[\n([\s\S]*?)\n\];/.exec(config)?.[1] ?? '';
  const line = [...layers.matchAll(/^ {2}\[([\s\S]*?)\],$/gm)].findIndex((match) => match[1]?.includes(`'${feature}'`));
  if (line < 0) throw new Error(`FEATURE_LAYERS in eslint.config.js does not list ${feature}`);
  return line;
}
