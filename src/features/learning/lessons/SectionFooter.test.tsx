import { render, screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import { SectionFooter } from '@/features/learning/lessons/SectionFooter';

const Nothing = () => null;

describe('SectionFooter', () => {
  it('is one labelled group that holds the section’s actions', () => {
    render(<SectionFooter><button type="button">Go deeper</button><button type="button">Start tangent</button></SectionFooter>);

    const footer = screen.getByRole('group', { name: 'Section actions' });
    expect(within(footer).getByRole('button', { name: 'Go deeper' })).toBeVisible();
    expect(within(footer).getByRole('button', { name: 'Start tangent' })).toBeVisible();
  });

  it('is empty when none of its actions render anything', () => {
    render(<SectionFooter><Nothing /></SectionFooter>);

    expect(screen.getByRole('group', { name: 'Section actions' })).toBeEmptyDOMElement();
  });

  it('right-aligns trailing actions in their own slot', () => {
    render(
      <SectionFooter trailing={<button type="button">Start tangent</button>}>
        <button type="button">Go deeper</button>
      </SectionFooter>,
    );

    const footer = screen.getByRole('group', { name: 'Section actions' });
    const tangent = within(footer).getByRole('button', { name: 'Start tangent' });
    expect(within(footer).getByRole('button', { name: 'Go deeper' })).toBeVisible();
    expect(tangent).toBeVisible();
    expect(tangent.parentElement).toHaveClass('ml-auto');
  });
});
