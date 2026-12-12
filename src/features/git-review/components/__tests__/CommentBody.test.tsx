import { render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { CommentBody } from '../CommentBody';

const viewer = vi.hoisted(() => vi.fn());

vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: (props: { content: string }) => {
    viewer(props);
    return <div>{props.content}</div>;
  },
}));

describe('CommentBody', () => {
  it('draws the words with no picture of their own, so an address a comment names is never loaded', () => {
    render(<CommentBody body="![](https://example.com/pixel?secret=1)" suggestion={null} />);
    expect(screen.getByText('![](https://example.com/pixel?secret=1)')).toBeInTheDocument();
    expect(viewer).toHaveBeenCalledWith(expect.objectContaining({ images: [], diagrams: false }));
  });

  it('shows a suggestion as the lines to put in place, and an empty one as a request to remove them', () => {
    const { rerender } = render(<CommentBody body="Use one" suggestion="let a = 1;" />);
    expect(screen.getByText('let a = 1;')).toBeInTheDocument();
    rerender(<CommentBody body="Drop them" suggestion="" />);
    expect(screen.getByText('Remove these lines.')).toBeInTheDocument();
  });
});
