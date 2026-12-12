import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it } from 'vitest';

import { useReviewViewStore } from '../../stores/reviewViewStore';
import { ReviewSelectionChip } from '../ReviewSelectionChip';

const initialView = useReviewViewStore.getInitialState();

beforeEach(() => useReviewViewStore.setState(initialView, true));

describe('the selection chip', () => {
  it('is nothing while no lines are picked', () => {
    const { container } = render(<ReviewSelectionChip />);
    expect(container).toBeEmptyDOMElement();
  });

  it('names the lines, the file and the side they are on', () => {
    useReviewViewStore.setState({ selection: { path: 'src/lib/a.rs', side: 'head', startLine: 11, lineCount: 2 } });
    render(<ReviewSelectionChip />);
    expect(screen.getByLabelText('Lines sent with this message')).toHaveTextContent('lines 11–12 · a.rs (head)');
    expect(screen.getByTitle('src/lib/a.rs, lines 11–12 (head)')).toBeInTheDocument();
  });

  it('says a single line in the singular and a removed line as base', () => {
    useReviewViewStore.setState({ selection: { path: 'a.rs', side: 'base', startLine: 7, lineCount: 1 } });
    render(<ReviewSelectionChip />);
    expect(screen.getByLabelText('Lines sent with this message')).toHaveTextContent('line 7 · a.rs (base)');
  });

  it('stops sending the lines, and clears them from the column, when it is removed', async () => {
    const user = userEvent.setup();
    useReviewViewStore.setState({ selection: { path: 'a.rs', side: 'head', startLine: 3, lineCount: 1 } });
    render(<ReviewSelectionChip />);
    await user.click(screen.getByRole('button', { name: 'Stop sending these lines' }));
    expect(useReviewViewStore.getState().selection).toBeNull();
    expect(screen.queryByLabelText('Lines sent with this message')).not.toBeInTheDocument();
  });
});
