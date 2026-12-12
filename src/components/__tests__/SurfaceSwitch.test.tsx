import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, useLocation } from 'react-router';
import { describe, expect, it } from 'vitest';

import { surfaceHref } from '@/shared/surfaces';

import { SurfaceSwitch } from '../SurfaceSwitch';

function Where() {
  const location = useLocation();
  return <p data-testid="where">{location.pathname + location.search}</p>;
}

describe('surfaceHref', () => {
  it('carries the repository, the file and the line in the query', () => {
    expect(surfaceHref('reviewer', { root: '/work/lattice', path: 'src/app.rs', line: 42 }))
      .toBe('/review?root=%2Fwork%2Flattice&path=src%2Fapp.rs&line=42');
    expect(surfaceHref('explorer', { root: '/work/lattice', path: 'src/app.rs', line: 42 }))
      .toBe('/explorer?root=%2Fwork%2Flattice&path=src%2Fapp.rs&line=42');
  });

  it('carries a line only with a file, and a file only with a repository', () => {
    expect(surfaceHref('reviewer', { root: '/work/lattice', line: 42 })).toBe('/review?root=%2Fwork%2Flattice');
    expect(surfaceHref('explorer', { root: null, path: 'src/app.rs', line: 42 })).toBe('/explorer');
  });

  it('leaves out a line that is not a line of a file', () => {
    for (const line of [0, -3, null, undefined]) {
      expect(surfaceHref('explorer', { root: '/r', path: 'a.ts', line })).toBe('/explorer?root=%2Fr&path=a.ts');
    }
    expect(surfaceHref('explorer', { root: '/r', path: 'a.ts', line: 7.9 })).toBe('/explorer?root=%2Fr&path=a.ts&line=7');
  });
});

describe('SurfaceSwitch', () => {
  function show(current: 'explorer' | 'reviewer') {
    render(
      <MemoryRouter initialEntries={['/start']}>
        <SurfaceSwitch current={current} target={{ root: '/work/lattice', path: 'src/app.rs', line: 12 }} />
        <Where />
      </MemoryRouter>,
    );
  }

  it('marks the screen it is on', () => {
    show('explorer');

    expect(screen.getByRole('tab', { name: 'Explorer' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('tab', { name: 'Reviewer' })).toHaveAttribute('aria-selected', 'false');
    expect(screen.getByRole('tablist', { name: 'Explorer or Reviewer' })).toBeInTheDocument();
  });

  it('flips to the other screen with what is open, from Explorer', async () => {
    show('explorer');

    await userEvent.click(screen.getByRole('tab', { name: 'Reviewer' }));

    expect(screen.getByTestId('where')).toHaveTextContent('/review?root=%2Fwork%2Flattice&path=src%2Fapp.rs&line=12');
  });

  it('flips back from Reviewer', async () => {
    show('reviewer');

    await userEvent.click(screen.getByRole('tab', { name: 'Explorer' }));

    expect(screen.getByTestId('where')).toHaveTextContent('/explorer?root=%2Fwork%2Flattice&path=src%2Fapp.rs&line=12');
  });

  it('stays where it is when the current screen is pressed', async () => {
    show('explorer');

    await userEvent.click(screen.getByRole('tab', { name: 'Explorer' }));

    expect(screen.getByTestId('where')).toHaveTextContent('/start');
  });
});
