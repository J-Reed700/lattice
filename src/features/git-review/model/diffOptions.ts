import type * as Wire from '@/lib/bindings';

/** How the backend diffs two texts (§6.6); the toolbar's whitespace control edits it. */
export type DiffOptions = Wire.DiffOptionsDto;

/**
 * Trailing whitespace and line endings don't count, so a CRLF-only change
 * doesn't read as a rewrite of the file.
 */
export const DEFAULT_DIFF_OPTIONS: DiffOptions = { whitespace: 'ignoreTrailing', eol: 'normalize' };

export interface WhitespacePreset {
  id: 'exact' | 'ignoreTrailing' | 'ignoreAll';
  label: string;
  options: DiffOptions;
}

/** The three whitespace readings the toolbar offers, each a whole `DiffOptions`. */
export const WHITESPACE_PRESETS: readonly WhitespacePreset[] = [
  { id: 'exact', label: 'Show every whitespace change', options: { whitespace: 'exact', eol: 'exact' } },
  { id: 'ignoreTrailing', label: 'Ignore trailing whitespace', options: DEFAULT_DIFF_OPTIONS },
  { id: 'ignoreAll', label: 'Ignore all whitespace', options: { whitespace: 'ignoreAll', eol: 'normalize' } },
];

/** The preset `options` match; the default's when a stored value matches none. */
export function whitespacePresetFor(options: DiffOptions): WhitespacePreset {
  return (
    WHITESPACE_PRESETS.find(
      (preset) => preset.options.whitespace === options.whitespace && preset.options.eol === options.eol,
    ) ?? WHITESPACE_PRESETS[1]
  );
}
