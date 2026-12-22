import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import '@/tests/interactionDom';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { learningPracticeProfileKey } from '@/features/learning/api/learningQueryKeys';
import type { CourseDrillsDto, DrillLessonDto, LearningPracticeProfileDto } from '@/lib/bindings';

import { DrillChoose } from './DrillChoose';
import { DEFAULT_OPTIONS, type DrillOptions } from './drillOptions';

const api = vi.hoisted(() => ({
  codeReviewLanguages: vi.fn(),
  courseDrills: vi.fn(),
  practiceLanguage: vi.fn(),
}));
vi.mock('@/features/learning/drills/api', () => ({ drillsApi: api }));

const profileApi = vi.hoisted(() => ({
  getProfile: vi.fn(),
}));
vi.mock('@/features/learning/practice/home/practiceHomeApi', () => ({ practiceHomeApi: profileApi }));

const profile = (language: string | null): LearningPracticeProfileDto => ({
  programId: 'course-1',
  details: '',
  language,
  interviewAt: null,
  company: null,
  role: null,
  revision: 0,
});

vi.mock('@tauri-apps/api/event', () => ({
  listen: () => Promise.resolve(() => undefined),
}));

function lesson(patch: Partial<DrillLessonDto> & Pick<DrillLessonDto, 'lessonId' | 'title'>): DrillLessonDto {
  return { standing: 'new', dueAt: null, fitsCode: true, fitsPassage: true, current: false, completed: false, ...patch };
}

function view(patch: Partial<CourseDrillsDto> = {}): CourseDrillsDto {
  return {
    language: 'python',
    nextCode: { lessonId: 'lesson-1', status: 'ready' },
    nextPassage: { lessonId: 'lesson-1', status: 'ready' },
    hasSources: true,
    modules: [
      {
        moduleId: 'module-1',
        title: 'Memory',
        lessons: [
          lesson({ lessonId: 'lesson-1', title: 'Retrieval' }),
          lesson({ lessonId: 'lesson-2', title: 'Spacing', fitsPassage: false }),
        ],
      },
    ],
    recent: [],
    ...patch,
  };
}

function show(options: Partial<DrillOptions> = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const onChange = vi.fn();
  const onStart = vi.fn();
  render(
    <QueryClientProvider client={client}>
      <DrillChoose
        programId="course-1"
        options={{ ...DEFAULT_OPTIONS, ...options }}
        onChange={onChange}
        onStart={onStart}
        onOpenAttempt={vi.fn()}
      />
    </QueryClientProvider>,
  );
  return { client, onChange, onStart, user: userEvent.setup() };
}

beforeEach(() => {
  for (const mock of Object.values(api)) mock.mockReset();
  profileApi.getProfile.mockReset();
  api.codeReviewLanguages.mockResolvedValue(['python', 'csharp', 'sql']);
  api.practiceLanguage.mockResolvedValue(null);
  profileApi.getProfile.mockResolvedValue(profile(null));
  api.courseDrills.mockImplementation((_programId: string, language: string | null) =>
    Promise.resolve(view({ language: language ?? 'python' })),
  );
});

describe('DrillChoose computed choices', () => {
  it('shows the explanation as chosen when the course has no code to drill, without changing the options', async () => {
    api.courseDrills.mockResolvedValue(view({ nextCode: null }));
    const { onChange, onStart, user } = show({ material: 'code' });

    const passage = await screen.findByRole('radio', { name: /An explanation of the lesson’s sources/ });
    await waitFor(() => expect(passage).toBeChecked());
    expect(onChange).not.toHaveBeenCalled();

    await waitFor(() => expect(screen.getByRole('button', { name: 'Start drill' })).toBeEnabled());
    await user.click(screen.getByRole('button', { name: 'Start drill' }));
    expect(onStart).toHaveBeenCalledWith(expect.objectContaining({ material: 'passage' }));
  });

  it('shows code as chosen when the course has no passage, without changing the options', async () => {
    api.courseDrills.mockResolvedValue(view({ nextPassage: null }));
    const { onChange } = show({ material: 'passage' });

    const code = await screen.findByRole('radio', { name: /^Code/ });
    await waitFor(() => expect(code).toBeChecked());
    expect(onChange).not.toHaveBeenCalled();
  });

  it('starts on the lesson next up when the lesson picked does not fit the material, without changing the options', async () => {
    const { onChange, onStart, user } = show({ material: 'passage', lessonId: 'lesson-2' });

    const select = await screen.findByRole('combobox', { name: 'Lesson' });
    await waitFor(() => expect(select).toBeEnabled());
    expect(select).toHaveTextContent('Next: Retrieval');
    expect(onChange).not.toHaveBeenCalled();

    await waitFor(() => expect(screen.getByRole('button', { name: 'Start drill' })).toBeEnabled());
    await user.click(screen.getByRole('button', { name: 'Start drill' }));
    expect(onStart).toHaveBeenCalledWith(expect.objectContaining({ lessonId: null }));
  });

  it('keeps a lesson that fits', async () => {
    const { onStart, user } = show({ material: 'code', lessonId: 'lesson-2' });

    const select = await screen.findByRole('combobox', { name: 'Lesson' });
    await waitFor(() => expect(select).toHaveTextContent('Spacing'));
    await user.click(screen.getByRole('button', { name: 'Start drill' }));
    expect(onStart).toHaveBeenCalledWith(expect.objectContaining({ lessonId: 'lesson-2' }));
  });
});

describe('DrillChoose language default from the practice profile', () => {
  it('asks the profile and then lists the course’s drills in its language', async () => {
    profileApi.getProfile.mockResolvedValue(profile('csharp'));
    show();

    expect(await screen.findByRole('combobox', { name: 'Language' })).toBeInTheDocument();
    await waitFor(() => expect(api.courseDrills).toHaveBeenCalledWith('course-1', 'csharp'));
    expect(profileApi.getProfile).toHaveBeenCalledWith('course-1');
    await waitFor(() => expect(screen.getByRole('combobox', { name: 'Language' })).toHaveTextContent('C#'));
  });

  it('starts in the profile’s language when none was picked', async () => {
    profileApi.getProfile.mockResolvedValue(profile('sql'));
    const { onStart, user } = show();

    await waitFor(() => expect(screen.getByRole('button', { name: 'Start drill' })).toBeEnabled());
    await user.click(screen.getByRole('button', { name: 'Start drill' }));
    expect(onStart).toHaveBeenCalledWith(expect.objectContaining({ language: 'sql' }));
  });

  it('prefers the language the learner picked to the profile’s', async () => {
    profileApi.getProfile.mockResolvedValue(profile('csharp'));
    show({ language: 'sql' });

    await waitFor(() => expect(api.courseDrills).toHaveBeenCalledWith('course-1', 'sql'));
    expect(api.courseDrills).not.toHaveBeenCalledWith('course-1', 'csharp');
  });

  it('falls back to the course’s own language when the profile names none', async () => {
    profileApi.getProfile.mockResolvedValue(profile(null));
    show();

    await waitFor(() => expect(api.courseDrills).toHaveBeenCalledWith('course-1', null));
    await waitFor(() => expect(screen.getByRole('combobox', { name: 'Language' })).toHaveTextContent('Python'));
  });

  it('falls back when the profile cannot be read', async () => {
    profileApi.getProfile.mockRejectedValue(new Error('no profile'));
    show();

    await waitFor(() => expect(api.courseDrills).toHaveBeenCalledWith('course-1', null));
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('falls back when the profile names a language drills are not written in', async () => {
    profileApi.getProfile.mockResolvedValue(profile('klingon'));
    show();

    await waitFor(() => expect(api.courseDrills).toHaveBeenCalledWith('course-1', null));
    expect(api.courseDrills).not.toHaveBeenCalledWith('course-1', 'klingon');
  });

  it('reacts when the practice profile cache updates without remounting', async () => {
    profileApi.getProfile.mockResolvedValue(profile(null));
    const { client } = show();

    await waitFor(() => expect(screen.getByRole('combobox', { name: 'Language' })).toHaveTextContent('Python'));
    act(() => {
      client.setQueryData(learningPracticeProfileKey('course-1'), profile('sql'));
    });
    await waitFor(() => expect(api.courseDrills).toHaveBeenLastCalledWith('course-1', 'sql'));
    await waitFor(() => expect(screen.getByRole('combobox', { name: 'Language' })).toHaveTextContent('SQL'));
  });
});

describe('DrillChoose words', () => {
  it('calls the timed mode Timed', async () => {
    show();
    const modes = await screen.findAllByRole('radio', { name: /Practice|Timed/ });
    expect(modes.map((mode) => within(mode.closest('label') as HTMLElement).getByText(/^(Practice|Timed)$/).textContent)).toEqual([
      'Practice',
      'Timed',
    ]);
    expect(screen.queryByRole('radio', { name: /Interview/ })).not.toBeInTheDocument();
  });

  it('uses passage-aware mode wording when reviewing an explanation', async () => {
    show({ material: 'passage' });
    await waitFor(() => expect(screen.getByRole('button', { name: 'Start drill' })).toBeEnabled());
    expect(screen.getByText(/find each error and say why it matters/)).toBeInTheDocument();
    expect(screen.getByText(/as in an exam: find the error that matters most first/)).toBeInTheDocument();
  });
});
