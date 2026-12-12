import tsParser from '@typescript-eslint/parser';
import { ESLint, Linter } from 'eslint';
import { describe, expect, it } from 'vitest';

/**
 * Review names a forge in one place: its label table (design §5.5 rule 7).
 * The lint rule that keeps it so must catch the shapes a component would
 * name a forge in, in the places Review uses them, refuse the forge's noun
 * for a change request in a component, let the table itself and every other
 * feature alone, and not cost Review's files the rules they share
 * `no-restricted-syntax` with.
 */

// Vitest runs from the repository root, where eslint.config.js lives.
const ROOT = process.cwd();

// One finding per line: each is a different way to name a forge.
const NAMES = `
const a = 'github';
const b = "GitLab";
const c = \`on GitHub\`;
const d = <span>GitHub</span>;
const e = <i title="gitlab.com" />;
`;
const NAME_COUNT = 5;
// One finding per line: each is a different way to say what a forge calls a change request.
const NOUNS = `
const f = 'Pull request';
const g = \`a merge request\`;
const h = <b>Merge  requests</b>;
`;
const NOUN_COUNT = 3;
// Nothing a component may not write.
const CLEAN = `
import { ReviewPage } from '@/features/git-review';
const labels = forgeLabels(kind);
const noun = labels.noun;
const neutral = 'change request';
const word = <p>Open the {labels.noun} on {labels.host}</p>;
`;
const GLOBAL_SWITCH = `const models = useDownloadedModels();\nvoid models.setActiveChatModel('ornith');\n`;
const NATIVE_IMPORT = `import { open } from '@tauri-apps/plugin-dialog';\nvoid open;\n`;

const NAME_MESSAGE = /^Name no forge here/;
const NOUN_MESSAGE = /^Say "change request"/;

async function lint(path: string, code: string): Promise<string[]> {
  const config = await new ESLint({ cwd: ROOT }).calculateConfigForFile(path);
  const rule = (config.rules as Record<string, Linter.RuleEntry> | undefined)?.['no-restricted-syntax'];
  if (!rule) return [];
  const linter = new Linter({ configType: 'flat' });
  return linter
    .verify(
      code,
      [
        {
          files: ['**/*.tsx'],
          languageOptions: { parser: tsParser, parserOptions: { ecmaFeatures: { jsx: true } } },
          rules: { 'no-restricted-syntax': rule },
        },
      ],
      'fixture.tsx',
    )
    .map((message) => message.message);
}

const named = (messages: string[]) => messages.filter((message) => NAME_MESSAGE.test(message));
const nouned = (messages: string[]) => messages.filter((message) => NOUN_MESSAGE.test(message));

// The first lint loads the whole ESLint config with its plugins, which takes
// longer than a unit test's default allowance on a busy machine.
const CONFIG_LOAD_TIMEOUT_MS = 30_000;

describe('Review names a forge only in its label table', { timeout: CONFIG_LOAD_TIMEOUT_MS }, () => {
  it.each([
    'src/features/git-review/components/forge/ChangeRequestHeader.tsx',
    'src/features/git-review/components/ReviewToolbar.tsx',
  ])('fails %s for every way of naming a forge', async (path) => {
    expect(named(await lint(path, NAMES))).toHaveLength(NAME_COUNT);
  });

  it.each([
    'src/features/git-review/model/forge.ts',
    'src/features/git-review/hooks/usePasteChangeRequest.ts',
    'src/features/git-review/api/forge.ts',
    'src/features/git-review/stores/forgeViewStore.ts',
  ])('fails %s for naming a forge, but lets it say change request', async (path) => {
    const messages = await lint(path, NAMES + NOUNS);
    expect(named(messages)).toHaveLength(NAME_COUNT);
    expect(nouned(messages)).toHaveLength(0);
  });

  it('refuses a component the forge’s noun for a change request', async () => {
    const messages = await lint('src/features/git-review/components/forge/OverviewColumn.tsx', NOUNS);
    expect(nouned(messages)).toHaveLength(NOUN_COUNT);
  });

  it('lets a component read the words from the table', async () => {
    expect(await lint('src/features/git-review/components/forge/ChangeRequestHeader.tsx', CLEAN)).toEqual([]);
  });

  it('lets the label table itself name them', async () => {
    expect(await lint('src/features/git-review/model/forgeLabels.ts', NAMES + NOUNS)).toEqual([]);
  });

  it('leaves tests and other features alone', async () => {
    expect(await lint('src/features/git-review/components/__tests__/ReviewToolbar.test.tsx', NAMES + NOUNS)).toEqual([]);
    expect(await lint('src/features/git-review/components/forge/__tests__/forgeFixtures.tsx', NAMES + NOUNS)).toEqual([]);
    expect(await lint('src/features/explorer/components/ExplorerPage.tsx', NAMES + NOUNS)).toEqual([]);
  });

  it('keeps the native-access rule and the chat-model rule on Review’s components', async () => {
    const messages = await lint('src/features/git-review/components/forge/OverviewColumn.tsx', NATIVE_IMPORT + GLOBAL_SWITCH);
    expect(messages.filter((message) => /^Views reach native plugins/.test(message))).toHaveLength(1);
    expect(messages.filter((message) => /^Only Settings changes the app-wide chat model/.test(message))).toHaveLength(1);
  });

  it('keeps the chat-model rule on the rest of Review', async () => {
    const messages = await lint('src/features/git-review/hooks/usePasteChangeRequest.ts', GLOBAL_SWITCH);
    expect(messages.filter((message) => /^Only Settings changes the app-wide chat model/.test(message))).toHaveLength(1);
  });
});
