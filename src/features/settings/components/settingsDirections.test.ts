import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';

import { describe, expect, it } from 'vitest';

import { SETTINGS_DOMAINS } from './settingsRegistry';

/**
 * Error messages, hints and the user guide send people to "Settings → …" in
 * plain text, much of it in Rust, where nothing ties it to the menu. This
 * reads them all, so a page can't be renamed or moved and leave them behind.
 */

// Vitest runs from the repository root.
const ROOT = process.cwd();
const SOURCES = ['crates', 'src', 'e2e', join('docs', 'user')];
const SKIPPED_FOLDERS = new Set(['target', 'node_modules', 'gen']);

const PLACES = SETTINGS_DOMAINS.flatMap((domain) => [
  ...domain.tabs.map((tab) => `${domain.label} → ${tab.label}`),
  domain.label,
]);

/** Pages of the computer's own Settings app, which the install guide names. */
const SYSTEM_PLACES = ['Privacy & Security', 'Apps → Installed apps'];

function textFiles(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) return SKIPPED_FOLDERS.has(entry.name) ? [] : textFiles(path);
    return entry.isFile() && /\.(rs|ts|tsx|md)$/.test(entry.name) ? [path] : [];
  });
}

/** Where each "Settings → …" in `text` points, as far as the next few words. */
function directions(text: string): string[] {
  // An arrow may be written as its code or ASCII/chevron variant, and a direction may wrap inside a comment or a Rust string.
  const unwrapped = text
    .replace(/\\u(?:2192|\{2192\})/gi, '→')
    .replace(/\s*\\?\r?\n\s*(?:\/\/[/!]?|\*)?\s*/g, ' ');
  return [...unwrapped.matchAll(/\bSettings (?:→|->|›|>) ([^"'`]{0,60})/g)].map((match) =>
    (match[1] ?? '').replace(/ (?:->|›|>) /g, ' → '),
  );
}

/** Whether `direction` names a page, or a group of them, and no page that isn't there. */
function isReal(direction: string): boolean {
  const systemPlace = SYSTEM_PLACES.find((label) => direction.startsWith(label));
  if (systemPlace) return !/^\w/.test(direction.slice(systemPlace.length));
  const place = PLACES.find((label) => direction.startsWith(label));
  if (!place) return false;
  const rest = direction.slice(place.length);
  // Past a page, "→ Activity" names a part of it; past a group, only a page may follow.
  return !/^\w/.test(rest) && (place.includes('→') || !rest.startsWith(' →'));
}

describe('directions to a settings page', () => {
  it('tells a real place from one that is not there', () => {
    const real = ['Models & AI → Catalog, then import', 'General.', 'Search & Indexing → Indexing → Activity', 'Privacy & Security.'];
    const missing = ['Downloaded', 'Chat', 'Models & AI → Downloaded', 'Generally', 'System → Log', 'Privacy & SecurityFoo'];
    expect(real.filter(isReal)).toEqual(real);
    expect(missing.filter(isReal)).toEqual([]);
  });

  it('follows a direction that wraps', () => {
    expect(directions('/// See Settings →\n    /// System → Logs.')).toEqual(['System → Logs.']);
    expect(directions('"pick one in Settings → Models & AI \\\n        → Catalog"')).toEqual(['Models & AI → Catalog']);
  });

  it('follows an arrow written as its code or ASCII/chevron variant', () => {
    expect(directions(String.raw`"Settings \u{2192} System \u2192 Logs"`)).toEqual(['System → Logs']);
    expect(directions('`Settings -> Connections`')).toEqual(['Connections']);
    expect(directions('Shown in Settings › Models.')).toEqual(['Models.']);
    expect(directions('Open Settings > General.')).toEqual(['General.']);
  });

  it('always names a page the settings menu has', () => {
    const wrong = SOURCES.flatMap((source) => textFiles(join(ROOT, source)))
      .filter((path) => !path.endsWith('settingsDirections.test.ts'))
      .flatMap((path) =>
        directions(readFileSync(path, 'utf8'))
          .filter((direction) => !isReal(direction))
          .map((direction) => `${relative(ROOT, path)}: Settings → ${direction}`),
      );
    expect(wrong).toEqual([]);
  });
});
