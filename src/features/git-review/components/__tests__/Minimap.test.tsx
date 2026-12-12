import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { createTestApi } from '@/tests/apiClient';

import { fileFixture } from '../../__tests__/fixtures';
import { gitReviewKeys } from '../../api/queries';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { Minimap, type MinimapProps } from '../Minimap';

const side = (lineCount: number): Wire.FileSideDto => ({
  text: 'x\n'.repeat(lineCount),
  binary: false,
  tooLarge: false,
  lossy: false,
  lfs: false,
  lineEnding: 'lf',
  lineCount,
  size: lineCount * 2,
});

const diffOf = (changes: Wire.LineChangeDto[], over: Partial<Wire.FileDiffDto> = {}): Wire.FileDiffDto => ({
  path: 'src/a.rs',
  base: side(280),
  head: side(280),
  diff: { changes, added: 10, removed: 0, whitespaceOnly: false },
  ...over,
});

const gradient = (container: HTMLElement) => container.querySelector<HTMLElement>('.review-minimap')?.style.getPropertyValue('--review-minimap');

function minimap(file: Partial<Wire.FileChangeDto>, cached?: Wire.FileDiffDto, over: Partial<MinimapProps> = {}) {
  const client = new QueryClient();
  if (cached) {
    client.setQueryData(gitReviewKeys.diff('r1', 's1', 'src/a.rs', useReviewViewStore.getState().diffOptions, false), cached);
  }
  return render(
    <ApiProvider client={createTestApi({})}>
      <QueryClientProvider client={client}>
        <Minimap file={fileFixture('src/a.rs', file)} reviewId="r1" snapshotId="s1" biggest={100} {...over} />
      </QueryClientProvider>
    </ApiProvider>,
  );
}

beforeEach(() => {
  useReviewViewStore.setState(useReviewViewStore.getInitialState(), true);
});

describe('Minimap', () => {
  it('is hidden from a screen reader: what it draws is in the file’s name and counts', () => {
    const { container } = minimap({});
    expect(container.querySelector('.review-minimap')).toHaveAttribute('aria-hidden', 'true');
  });

  it('draws the size of the change from the counts when the diff has not been read', () => {
    const { container } = minimap({ added: 20, removed: 5 });
    // 25 lines of 100: half the strip, added first.
    expect(gradient(container)).toContain('hsl(var(--success) / 0.75) 40.00%');
    expect(gradient(container)).toContain('hsl(var(--danger) / 0.75) 50.00%');
  });

  it('draws nothing for a file whose counts are not in yet', () => {
    const { container } = minimap({ added: null, removed: null });
    expect(gradient(container)).toBe('none');
  });

  it('draws where the hunks are once the diff has been read, from the cache and without asking', () => {
    const hunk: Wire.LineChangeDto = { old: { start: 1, count: 0 }, new: { start: 1, count: 10 }, inline: [] };
    const { container } = minimap({ added: 10, removed: 0 }, diffOf([hunk]));
    // Ten of the first cell's ten lines are added, and nothing after.
    expect(gradient(container)).toContain('hsl(var(--success) / 0.90) 0.00%, hsl(var(--success) / 0.90) 3.57%');
    expect(gradient(container)).toContain('transparent 3.57%, transparent 100.00%');
  });

  it('draws an added file as one block of added lines, and a deleted file as one of removed lines', () => {
    const hunk: Wire.LineChangeDto = { old: { start: 0, count: 0 }, new: { start: 1, count: 5 }, inline: [] };
    const added = minimap({ status: 'added' });
    expect(gradient(added.container)).toBe(
      'linear-gradient(to right, hsl(var(--success) / 0.90) 0.00%, hsl(var(--success) / 0.90) 100.00%)',
    );
    added.unmount();
    const deleted = minimap({ status: 'deleted' }, diffOf([hunk], { head: null }));
    expect(gradient(deleted.container)).toContain('hsl(var(--danger) / 0.90) 0.00%, hsl(var(--danger) / 0.90) 100.00%');
  });

  it('runs down the strip when it is asked to', () => {
    const { container } = minimap({ added: 20, removed: 5 }, undefined, { direction: 'to bottom' });
    expect(gradient(container)?.startsWith('linear-gradient(to bottom, ')).toBe(true);
  });
});
