import { act, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { fileFixture } from '../../__tests__/fixtures';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { FileRail } from '../FileRail';

const FILES = [
  fileFixture('src/main.rs', { status: 'modified', viewed: 'yes' }),
  fileFixture('src/new.rs', { status: 'added' }),
  fileFixture('docs/guide.md', { status: 'renamed', oldPath: 'docs/old.md', viewed: 'changedSince' }),
  fileFixture('README.md', { status: 'deleted' }),
];

afterEach(() => useReviewViewStore.setState(useReviewViewStore.getInitialState(), true));

describe('the file list', () => {
  it('lists each file with its status, its name and the folder it is in', () => {
    render(<FileRail files={FILES} focusedPath={null} onSelect={vi.fn()} />);
    const rail = screen.getByRole('navigation', { name: 'Files in this review' });
    expect(within(rail).getAllByRole('button').map((button) => button.getAttribute('title'))).toEqual([
      'src/main.rs',
      'src/new.rs',
      'docs/guide.md',
      'README.md',
    ]);
    const main = within(rail).getByRole('button', { name: /src\/main\.rs/ });
    expect(main).toHaveTextContent('main.rs');
    expect(main).toHaveTextContent('src');
    // The letter says what the tint can't.
    expect(within(main).getByRole('img', { name: 'Modified' })).toHaveTextContent('M');
    expect(within(within(rail).getByRole('button', { name: /src\/new\.rs/ })).getByRole('img', { name: 'Added' })).toHaveTextContent('A');
    expect(within(within(rail).getByRole('button', { name: /docs\/guide\.md/ })).getByRole('img', { name: 'Renamed' })).toHaveTextContent('R');
    expect(within(within(rail).getByRole('button', { name: /README\.md/ })).getByRole('img', { name: 'Deleted' })).toHaveTextContent('D');
  });

  it('says in words which files are viewed, and which changed since', () => {
    render(<FileRail files={FILES} focusedPath={null} onSelect={vi.fn()} />);
    expect(screen.getByRole('button', { name: 'src/main.rs, modified, viewed' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'docs/guide.md, renamed, changed since viewed' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'src/new.rs, added' })).toBeInTheDocument();
  });

  it('lists the files in the order the strip shows its columns', () => {
    render(<FileRail files={FILES} focusedPath={null} onSelect={vi.fn()} />);
    const order = () => screen.getAllByRole('button').map((button) => button.getAttribute('title'));
    expect(order()).toEqual(['src/main.rs', 'src/new.rs', 'docs/guide.md', 'README.md']);
    act(() => useReviewViewStore.getState().setColumnOrder('unviewed'));
    expect(order()).toEqual(['src/new.rs', 'docs/guide.md', 'README.md', 'src/main.rs']);
  });

  it('shows a file at the top level by its name alone', () => {
    render(<FileRail files={FILES} focusedPath={null} onSelect={vi.fn()} />);
    expect(screen.getByRole('button', { name: /README\.md/ })).toHaveTextContent(/^D?README\.md$/);
  });

  it('marks the focused file, and only it', () => {
    render(<FileRail files={FILES} focusedPath="src/new.rs" onSelect={vi.fn()} />);
    expect(screen.getByRole('button', { name: /src\/new\.rs/ })).toHaveAttribute('aria-current', 'true');
    expect(screen.getAllByRole('button').filter((button) => button.hasAttribute('aria-current'))).toHaveLength(1);
  });

  it('reports the file that was pressed', async () => {
    const onSelect = vi.fn();
    render(<FileRail files={FILES} focusedPath={null} onSelect={onSelect} />);
    await userEvent.setup().click(screen.getByRole('button', { name: /docs\/guide\.md/ }));
    expect(onSelect).toHaveBeenCalledWith('docs/guide.md');
  });

  it('keeps the focused file in view as the focus moves', () => {
    const scrollIntoView = vi.fn();
    Element.prototype.scrollIntoView = scrollIntoView;
    const { rerender } = render(<FileRail files={FILES} focusedPath={null} onSelect={vi.fn()} />);
    scrollIntoView.mockClear();
    rerender(<FileRail files={FILES} focusedPath="README.md" onSelect={vi.fn()} />);
    expect(scrollIntoView).toHaveBeenCalledWith({ block: 'nearest' });
  });
});
