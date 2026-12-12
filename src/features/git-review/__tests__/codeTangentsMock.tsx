import { vi } from 'vitest';

import type { CodeAnchor, CodeTangent, CodeTangentSummary } from '@/features/code-tangents';

/**
 * What tests of Review use in place of `@/features/code-tangents`, whose own
 * tests cover it: the tangents each file has (and the counts the lists of files
 * read, which follow from them), and a question box and card that
 * do just enough to be driven. Use it from a factory:
 * `vi.mock('@/features/code-tangents', async () => (await import('../../__tests__/codeTangentsMock')).codeTangentsModule())`.
 */
export const codeTangentState = {
  /** The tangents each file of the repository has, by path. */
  byPath: new Map<string, CodeTangent[]>(),
  /** What the question box was last opened on. */
  asked: [] as CodeAnchor[],
};

export const resetCodeTangents = (): void => {
  codeTangentState.byPath.clear();
  codeTangentState.asked.length = 0;
};

export const tangentFixture = (id: string, over: Partial<CodeAnchor> = {}, rest: Partial<CodeTangent> = {}): CodeTangent => ({
  id,
  title: `Question ${id}`,
  updatedAt: 1_700_000_000_000,
  replies: 0,
  parentId: 'parent',
  inherited: 1,
  anchor: {
    root: '/code/lattice',
    path: 'src/a.rs',
    startLine: 2,
    lineCount: 1,
    revision: null,
    excerpt: 'line two',
    surface: 'review',
    reviewId: 'r1',
    ...over,
  },
  ...rest,
});

/** The counts the backend would give for `byPath`: a row for each file and version of it. */
const summariesOfState = (): CodeTangentSummary[] =>
  [...codeTangentState.byPath].flatMap(([path, tangents]) => {
    const counts = new Map<string | null, number>();
    for (const { anchor } of tangents) counts.set(anchor.revision, (counts.get(anchor.revision) ?? 0) + 1);
    return [...counts].map(([revision, count]) => ({ path, revision, count }));
  });

export const codeTangentsModule = () => ({
  useCodeTangentSummaries: vi.fn((root: string | null) => ({
    summaries: root !== null ? summariesOfState() : [],
    isPending: false,
  })),
  useCodeTangents: (root: string | null, path: string | null) => ({
    tangents: root !== null && path !== null ? (codeTangentState.byPath.get(path) ?? []) : [],
    isPending: false,
  }),
  useAskCodeTangent: () => ({ ask: vi.fn(), asking: false }),
  useCodeTangentSurface: vi.fn(),
  AskTangentPopover: ({ anchor, onAsked, onCancel }: { anchor: CodeAnchor; onAsked: (tangent: CodeTangent) => void; onCancel: () => void }) => {
    codeTangentState.asked.push(anchor);
    return (
      <div role="dialog" aria-label="Ask a tangent">
        <button type="button" onClick={() => onAsked(tangentFixture('new', anchor))}>
          Send question
        </button>
        <button type="button" onClick={onCancel}>
          Cancel question
        </button>
      </div>
    );
  },
  CodeTangentCard: ({ tangent, onClose, autoFocus }: { tangent: CodeTangent; onClose: () => void; autoFocus?: boolean }) => (
    <section aria-label={`Card of ${tangent.title}`} data-autofocus={autoFocus ? 'yes' : undefined}>
      <button type="button" onClick={onClose}>
        Put away
      </button>
    </section>
  ),
});
