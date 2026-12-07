import type { ReactNode } from 'react';

import { useQuery } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import type { ApiClient } from '@/contexts/ApiContext';
import { learningProgramKey, learningSourcesKey } from '@/features/learning/api/learningQueryKeys';
import { DeepenActions, LessonDeepDive } from '@/features/learning/lessons/LessonDeepDive';
import { LessonDeepDiveScope, useSectionDeepDive } from '@/features/learning/lessons/LessonDeepDiveScope';
import { SectionFooter } from '@/features/learning/lessons/SectionFooter';
import { MAX_DEEP_DIVE_FOCUS_CHARS, type LearningDeepDiveDto } from '@/lib/bindings';
import { deferred } from '@/tests/deferred';
import { apiWrapper, renderWithApi } from '@/tests/renderWithApi';

vi.mock('@/features/reading/components/viewers/MarkdownViewer', () => ({
  MarkdownViewer: ({ content }: { content: string }) => <div>{content}</div>,
}));

const TIDES: LearningDeepDiveDto = {
  content: 'The tidal crest trails the Moon because the ocean basins take hours to respond.',
  sourceIds: ['src-1'],
};
const SOURCES = [
  { id: 'src-1', title: 'Tides Reference', url: 'https://example.com/tides', excerpt: 'Tidal lag.', acquiredAt: 1 },
];
const REQUEST = { programId: 'program-1', lessonId: 'lesson-1', sectionIndex: 0 };

type Deepen = ApiClient['deepenLearningSection'];
const written = { lessonId: 'lesson-1', sectionIndex: 0, deepDive: TIDES };

/** The views a deep dive refreshes: the program it is saved on, and the sources its research may have added. */
function Views({ loadProgram, loadSources }: { loadProgram: () => Promise<string>; loadSources: () => Promise<string> }) {
  useQuery({ queryKey: learningProgramKey('program-1'), queryFn: loadProgram });
  useQuery({ queryKey: learningSourcesKey('program-1'), queryFn: loadSources });
  return null;
}

const loaded = async () => 'loaded';

function section(
  deepDive: LearningDeepDiveDto | null,
  { wrap = (viewer: ReactNode) => viewer, loadProgram = loaded, loadSources = loaded } = {},
) {
  return (
    <LessonDeepDiveScope programId="program-1" lessonId="lesson-1" sectionIndex={0} deepenable deepDive={deepDive}>
      <Views loadProgram={loadProgram} loadSources={loadSources} />
      <LessonDeepDive sectionTitle="Tides" sources={SOURCES} wrap={wrap} />
      <SectionFooter><DeepenActions /></SectionFooter>
    </LessonDeepDiveScope>
  );
}

const footer = () => screen.getByRole('group', { name: 'Section actions' });

/** Asks for a deep dive straight from the scope, as anything but the footer's buttons would. */
function Ask() {
  const { deepen, isPending } = useSectionDeepDive();
  return <button type="button" onClick={() => deepen(null)}>{isPending ? 'Asked' : 'Ask'}</button>;
}

describe('a section’s deep dive', () => {
  it('shows the saved deep dive from the section, collapsed until it is opened', async () => {
    const user = userEvent.setup();
    renderWithApi(section(TIDES, { wrap: (viewer) => <div data-testid="wrapped">{viewer}</div> }));

    const toggle = screen.getByRole('button', { name: 'Deep dive into “Tides”' });
    expect(toggle).toHaveTextContent('Deep dive');
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText(/ocean basins take hours/)).toBeNull();

    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByTestId('wrapped')).toHaveTextContent('ocean basins take hours');
    expect(screen.getByText(/Tides Reference/)).toBeVisible();
    expect(screen.getByText(/grounded in cited sources/i)).toBeVisible();

    await user.click(toggle);
    expect(screen.queryByText(/ocean basins take hours/)).toBeNull();
  });

  it('keeps its actions in the section’s footer, opened or not', async () => {
    const user = userEvent.setup();
    renderWithApi(section(TIDES));

    expect(within(footer()).getByRole('button', { name: 'Go even deeper' })).toBeVisible();
    expect(within(footer()).getByRole('button', { name: 'Specific focus' })).toBeVisible();

    const toggle = screen.getByRole('button', { name: 'Deep dive into “Tides”' });
    await user.click(toggle);

    const panel = document.getElementById(toggle.getAttribute('aria-controls')!)!;
    expect(within(panel).queryByRole('button')).toBeNull();
    expect(within(footer()).getByRole('button', { name: 'Go even deeper' })).toBeVisible();
    expect(screen.getAllByRole('group', { name: 'Section actions' })).toHaveLength(1);
  });

  it('offers to go deeper once, and to go even deeper when the section has a saved deep dive', () => {
    const none = renderWithApi(section(null));
    expect(within(footer()).getByRole('button', { name: 'Go deeper' })).toBeVisible();
    expect(within(footer()).queryByRole('button', { name: 'Go even deeper' })).toBeNull();
    none.unmount();

    renderWithApi(section(TIDES));
    expect(within(footer()).getByRole('button', { name: 'Go even deeper' })).toBeVisible();
    expect(within(footer()).queryByRole('button', { name: 'Go deeper' })).toBeNull();
  });

  it('writes a deep dive on request, refreshes the program and the sources, and opens the panel once the program carries it', async () => {
    const user = userEvent.setup();
    const deepen = vi.fn<Deepen>().mockResolvedValue({ ok: true, data: written });
    const loadProgram = vi.fn(loaded);
    const loadSources = vi.fn(loaded);
    const view = renderWithApi(section(null, { loadProgram, loadSources }), { deepenLearningSection: deepen });
    await waitFor(() => expect(loadProgram).toHaveBeenCalledTimes(1));

    await user.click(screen.getByRole('button', { name: 'Go deeper' }));

    await waitFor(() => expect(deepen).toHaveBeenCalledWith({ ...REQUEST, focus: null }));
    await waitFor(() => expect(loadProgram).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(loadSources).toHaveBeenCalledTimes(2));

    view.rerender(section(TIDES, { loadProgram, loadSources }));
    expect(screen.getByRole('button', { name: 'Deep dive into “Tides”' })).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText(/ocean basins take hours/)).toBeVisible();
  });

  it('disables its actions while a deep dive is being written', async () => {
    const user = userEvent.setup();
    const pending = deferred<Awaited<ReturnType<Deepen>>>();
    renderWithApi(section(null), { deepenLearningSection: vi.fn<Deepen>().mockReturnValue(pending.promise) });

    await user.click(screen.getByRole('button', { name: 'Go deeper' }));

    expect(await within(footer()).findByRole('button', { name: 'Going deeper…' })).toBeDisabled();
    expect(within(footer()).getByRole('button', { name: 'Specific focus' })).toBeDisabled();
    pending.resolve({ ok: true, data: written });
    expect(await within(footer()).findByRole('button', { name: 'Go deeper' })).toBeEnabled();
  });

  it('says a deep dive is being written while it is', async () => {
    const user = userEvent.setup();
    const pending = deferred<Awaited<ReturnType<Deepen>>>();
    renderWithApi(section(null), { deepenLearningSection: vi.fn<Deepen>().mockReturnValue(pending.promise) });
    expect(screen.queryByText(/Writing a deep dive/)).toBeNull();

    await user.click(screen.getByRole('button', { name: 'Go deeper' }));

    expect(await screen.findByText('Writing a deep dive of “Tides”…')).toBeVisible();
    pending.resolve({ ok: true, data: written });
    await waitFor(() => expect(screen.queryByText(/Writing a deep dive/)).toBeNull());
  });

  it('announces that through a live region mounted before it starts, apart from the saved text', async () => {
    const user = userEvent.setup();
    const pending = deferred<Awaited<ReturnType<Deepen>>>();
    const { container } = renderWithApi(section(TIDES), { deepenLearningSection: vi.fn<Deepen>().mockReturnValue(pending.promise) });
    const region = container.querySelector('[aria-live="polite"]');
    expect(region).toBeEmptyDOMElement();

    await user.click(screen.getByRole('button', { name: 'Go even deeper' }));

    expect(await screen.findByText('Writing a deep dive of “Tides”…')).toBeVisible();
    expect(container.querySelector('[aria-live="polite"]')).toBe(region);
    expect(region).toHaveTextContent('Writing a deep dive of “Tides”…');
    expect(region).not.toContainElement(screen.getByRole('button', { name: 'Deep dive into “Tides”' }));
    pending.resolve({ ok: true, data: written });
    await waitFor(() => expect(region).toBeEmptyDOMElement());
  });

  it('sends no second request while a deep dive is being written, from wherever it is asked for', async () => {
    const user = userEvent.setup();
    const deepen = vi.fn<Deepen>().mockReturnValue(new Promise(() => undefined));
    renderWithApi(
      <LessonDeepDiveScope programId="program-1" lessonId="lesson-1" sectionIndex={0} deepenable deepDive={null}>
        <Ask />
      </LessonDeepDiveScope>,
      { deepenLearningSection: deepen },
    );

    await user.click(screen.getByRole('button', { name: 'Ask' }));
    await user.click(await screen.findByRole('button', { name: 'Asked' }));

    expect(deepen).toHaveBeenCalledTimes(1);
  });

  it('is still being written when the learner comes back to the section', async () => {
    const user = userEvent.setup();
    const pending = deferred<Awaited<ReturnType<Deepen>>>();
    const deepen = vi.fn<Deepen>().mockReturnValue(pending.promise);
    const wrapper = apiWrapper({ deepenLearningSection: deepen });
    const first = render(section(null), { wrapper });
    await user.click(screen.getByRole('button', { name: 'Go deeper' }));
    expect(await within(footer()).findByRole('button', { name: 'Going deeper…' })).toBeDisabled();
    first.unmount();

    render(section(null), { wrapper });

    expect(await within(footer()).findByRole('button', { name: 'Going deeper…' })).toBeDisabled();
    expect(within(footer()).getByRole('button', { name: 'Specific focus' })).toBeDisabled();
    pending.resolve({ ok: true, data: written });
    expect(await within(footer()).findByRole('button', { name: 'Go deeper' })).toBeEnabled();
    expect(deepen).toHaveBeenCalledTimes(1);
  });

  it('shows why a deep dive failed to a learner who left while it was being written', async () => {
    const user = userEvent.setup();
    const pending = deferred<Awaited<ReturnType<Deepen>>>();
    const wrapper = apiWrapper({ deepenLearningSection: vi.fn<Deepen>().mockReturnValue(pending.promise) });
    const first = render(section(null), { wrapper });
    await user.click(screen.getByRole('button', { name: 'Go deeper' }));
    await within(footer()).findByRole('button', { name: 'Going deeper…' });
    first.unmount();

    render(section(null), { wrapper });
    pending.resolve({ ok: false, error: 'The model is unavailable.' });

    expect(await screen.findByRole('alert')).toHaveTextContent('The model is unavailable.');
    expect(within(footer()).getByRole('button', { name: 'Go deeper' })).toBeEnabled();
  });

  it('shows why a deep dive could not be written and keeps the offer to try again', async () => {
    const user = userEvent.setup();
    renderWithApi(section(null), { deepenLearningSection: vi.fn<Deepen>().mockResolvedValue({ ok: false, error: 'The model is unavailable.' }) });

    await user.click(screen.getByRole('button', { name: 'Go deeper' }));

    expect(await screen.findByRole('alert')).toHaveTextContent('The model is unavailable.');
    expect(screen.getByRole('button', { name: 'Go deeper' })).toBeEnabled();
  });

  describe('naming a focus', () => {
    it('asks for a focus bounded by the backend limit, trims it on submit, and closes the form once the deep dive is written', async () => {
      const user = userEvent.setup();
      const deepen = vi.fn<Deepen>().mockResolvedValue({ ok: true, data: written });
      renderWithApi(section(null), { deepenLearningSection: deepen });

      await user.click(screen.getByRole('button', { name: 'Specific focus' }));
      const focus = screen.getByLabelText('Specific focus for deeper breakdown');
      expect(focus).toHaveFocus();
      expect(focus).toHaveAttribute('maxlength', String(MAX_DEEP_DIVE_FOCUS_CHARS));
      expect(screen.getByRole('button', { name: 'Deepen' })).toBeDisabled();

      await user.type(focus, '  why it lags  ');
      await user.click(screen.getByRole('button', { name: 'Deepen' }));

      await waitFor(() => expect(deepen).toHaveBeenCalledWith({ ...REQUEST, focus: 'why it lags' }));
      await waitFor(() => expect(screen.queryByLabelText('Specific focus for deeper breakdown')).toBeNull());
      expect(screen.getByRole('button', { name: 'Specific focus' })).toHaveAttribute('aria-expanded', 'false');
    });

    it('ignores form submission when the focus is empty or whitespace-only', async () => {
      const user = userEvent.setup();
      const deepen = vi.fn<Deepen>().mockResolvedValue({ ok: true, data: written });
      renderWithApi(section(null), { deepenLearningSection: deepen });

      await user.click(screen.getByRole('button', { name: 'Specific focus' }));
      const focus = screen.getByLabelText('Specific focus for deeper breakdown');
      await user.type(focus, '   {Enter}');

      expect(deepen).not.toHaveBeenCalled();
    });

    it('can be cancelled from the footer, whether or not the section has a saved deep dive', async () => {
      const user = userEvent.setup();
      renderWithApi(section(TIDES));

      await user.click(screen.getByRole('button', { name: 'Specific focus' }));
      expect(screen.getByLabelText('Specific focus for deeper breakdown')).toBeVisible();

      await user.click(screen.getByRole('button', { name: 'Cancel focus' }));
      expect(screen.queryByLabelText('Specific focus for deeper breakdown')).toBeNull();
    });
  });
});
