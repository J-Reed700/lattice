import { learningProgramKey } from '@/features/learning/api/learningQueryKeys';
import type { CommandArgs, CommandResults } from '@/lib/bindings';
import { apiCall, type CommandArgList, type CommandName } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

import { queryClient } from './queryClient';

export type StudyTab = 'study' | 'starting_point' | 'lessons' | 'sources' | 'quizzes' | 'plan' | 'portability' | 'workbench' | 'practical' | 'notebook' | 'recall' | 'canvas' | 'tutor' | 'drills';
export type StudyScreen = 'import' | 'export-all';
export type StudyRecallView = 'lesson' | 'evolution' | 'brain-dump';
export type StudyAttemptMode = 'practice' | 'feynman';
export type StudyDestination = { programId?: string; tab?: StudyTab; lessonId?: string; moduleId?: string; formId?: string; deckId?: string; flashcards?: boolean; tangentId?: string; screen?: StudyScreen; recallView?: StudyRecallView; attemptMode?: StudyAttemptMode;
  /** Open the lesson's claim review screen (`?review=claims`). */
  review?: 'claims' };
// `withdrawsOn` names the result `outcome` tag that means the request did
// nothing (a closed save or folder dialog), so its receipt is withdrawn.
type TaskDescription = { title: string; detail: string; involves: string[]; tab?: StudyTab; screen?: StudyScreen; quickStart?: boolean; withdrawsOn?: string };

const model = (title: string, tab: StudyTab, ...involves: string[]): TaskDescription => ({
  title, tab, involves, quickStart: true,
  detail: 'This task uses your model to prepare a result. Generating and checking material can take several minutes.',
});
const source = (title: string, ...involves: string[]): TaskDescription => ({
  title, tab: 'sources', involves, quickStart: true,
  detail: 'Large references and slow websites can take a while to read and save.',
});

// Describe the work, never manufacture a current stage or percentage from a timer.
const descriptions: Record<string, TaskDescription> = {
  start_learning_diagnostic: model('Preparing your starting-point check', 'starting_point', 'Use the course goals to create questions', 'Save the questions for you to answer'),
  submit_learning_diagnostic: model('Reviewing your starting-point answers', 'starting_point', 'Assess your answers', 'Save recommendations for your learning plan'),
  generate_learning_card_drafts: model('Creating recall cards', 'recall', 'Read the lesson and its references', 'Draft questions and answers for your review'),
  request_learning_tutor_response: model('Preparing tutor feedback', 'workbench', 'Read your question and current work', 'Prepare guidance for this practice session'),
  reveal_learning_practice_solution: model('Preparing the worked solution', 'workbench', 'Read the assignment and references', 'Explain a solution you can compare with your work'),
  submit_learning_practice_attempt: model('Reviewing your practice work', 'workbench', 'Assess your submitted work', 'Save feedback and suggested next steps'),
  submit_learning_assessment_form: model('Grading your quiz', 'quizzes', 'Grade the keyed answers', 'Queue your written answers for your model', 'Save the result and its evidence'),
  generate_learning_practical_activity: model('Building your practical activity', 'practical', 'Design an activity for this lesson', 'Prepare the instructions and evaluation criteria'),
  send_learning_simulation_turn: model('Preparing the next simulation turn', 'practical', 'Read your response and the simulation history', 'Generate the next turn'),
  finish_learning_simulation: model('Reviewing your simulation', 'practical', 'Evaluate the completed conversation', 'Save feedback on your performance'),
  prepare_learning_runtime_preset: { title: 'Setting up your practice environment', tab: 'practical', quickStart: true, detail: 'The first setup may need a large download. You can browse your course while it runs.', involves: ['Check the local container engine', 'Download the environment if needed', 'Save the environment for future exercises'] },
  add_learning_web_source: source('Saving your reference page', 'Fetch the selected page', 'Extract and save its text as a course reference'),
  add_learning_document_source: source('Saving your document reference', 'Read the selected document', 'Save a reference version for this course'),
  add_learning_text_source: source('Saving your reference text', 'Save your text as a course reference'),
  refresh_learning_source: source('Checking your reference for updates', 'Fetch the source again', 'Compare it with the saved version'),
  search_learning_sources_semantically: { ...source('Finding relevant passages', 'Search the saved references for relevant passages'), detail: 'Searching the text saved in this course for relevant evidence.' },
  course_drills: { title: 'Loading your review drills', tab: 'drills', detail: 'This is taking longer than usual. The request is still waiting for a response.', involves: ['Read the course’s lessons and its drills'] },
  start_course_drill: { title: 'Starting your review drill', tab: 'drills', detail: 'Waiting for the app to take a drill or start writing one.', involves: ['Take a ready drill of the lesson, or start writing one'] },
  export_learning_pack: { title: 'Exporting your study pack', tab: 'portability', quickStart: true, detail: 'Larger courses and attachments take longer to package.', involves: ['Collect the selected course material', 'Write the study pack to your chosen location'] },
  preview_learning_pack_import: { title: 'Checking your study pack', tab: 'portability', screen: 'import', quickStart: true, detail: 'Reading the pack and checking its contents before you decide what to import.', involves: ['Read and validate the pack', 'Prepare an import preview'] },
  apply_learning_pack_import: { title: 'Importing your study pack', tab: 'portability', screen: 'import', quickStart: true, detail: 'Saving the selected material into your library.', involves: ['Import the selected material', 'Record the import result'] },
  save_learning_pack_as: { withdrawsOn: 'cancelled', title: 'Saving your course to a file', tab: 'portability', quickStart: true, detail: 'Choose where to save the file. Larger courses take longer to package.', involves: ['Choose where to save the course file', 'Collect the course and your progress', 'Write the file to the chosen location'] },
  export_all_learning_packs: { withdrawsOn: 'cancelled', title: 'Exporting all your courses', tab: 'portability', screen: 'export-all', quickStart: true, detail: 'Each course is saved as its own file in the folder you choose. A large library takes a while.', involves: ['Choose a folder', 'Save each course to its own file', 'Report any course that could not be exported'] },
  change_learning_course_plan_entries: model('Changing the planned topics', 'lessons', 'Read your request and the planned topics', "Rewrite the chosen lessons' topics"),
  deepen_learning_section: model('Going deeper into a section', 'lessons', 'Read the section and its course sources', 'Search for further references if needed', 'Write and save the deep dive with its citations'),
  critique_lesson_response: model('Checking your reasoning', 'lessons', 'Read your written answer', 'Compare your reasoning against the lesson'),
  attach_learning_claim_evidence: model('Checking statements against your source', 'lessons', 'Save the source to the course', 'Check the waiting statements against it'),
  attach_learning_lesson_source: model('Checking the lesson against your source', 'lessons', 'Save the source to the course', 'Check every open statement of the lesson against it'),
  generate_study_deck: { ...model('Creating your flashcard deck', 'recall', 'Read the selected documents', 'Generate cited questions and answers', 'Save your deck'), tab: undefined },
  generate_conversation_study_deck: { ...model('Creating flashcards from your conversation', 'recall', 'Read the verified claims and citations', 'Create and save a deck from those claims'), tab: undefined },
  create_interview_study_deck: {
    title: 'Creating your interview recall deck',
    tab: undefined,
    detail: 'Waiting for the app to save the interview questions and answer guides as a recall deck.',
    involves: ['Read the interview questions and answer guides', 'Create and save a recall deck for spaced practice'],
  },
};

// These operations already expose real progress and controls in Studio. A job
// start/retry response only acknowledges queuing; it is not job completion.
const dedicatedProgress = new Set([
  'generate_learning_program', 'repair_learning_outline', 'cancel_learning_outline', 'list_learning_outline_runs',
  'prepare_learning_lesson', 'prepare_learning_module', 'prepare_learning_lessons', 'prepare_learning_ahead', 'start_learning_generation_job', 'retry_learning_generation_job',
  'cancel_learning_generation_job', 'prioritize_learning_generation_job', 'reset_learning_lesson_preparation', 'start_learning_practical_run', 'cancel_learning_practical_run',
  'prepare_learning_quiz_bank', 'resume_learning_quiz_grading', 'plan_learning_course',
]);

function describe(command: string): TaskDescription {
  if (descriptions[command]) return descriptions[command];
  const read = /^(get|list|search|match)_/.test(command);
  const tab: StudyTab | undefined = command.includes('source') ? 'sources'
    : command.includes('canvas') ? 'canvas' : command.includes('recall') || command.includes('card') ? 'recall'
      : command.includes('practical') || command.includes('runtime') || command.includes('simulation') ? 'practical'
        : command.includes('assessment') || command.includes('quiz') ? 'quizzes' : command.includes('practice') ? 'workbench'
          : command.includes('diagnostic') ? 'starting_point' : command.includes('course_plan') ? 'lessons' : command.includes('curriculum') || command.includes('plan') ? 'plan'
            : command.includes('pack') || command.includes('portability') ? 'portability'
              : command.includes('memory') || command.includes('note') ? 'notebook' : 'lessons';
  const names: Record<StudyTab, string> = { study: 'study guide', sources: 'references', canvas: 'canvas', recall: 'recall cards', practical: 'practice environment', quizzes: 'quizzes', workbench: 'practice session', starting_point: 'starting-point check', plan: 'learning plan', portability: 'study packs', notebook: 'notebook', lessons: 'course', tutor: 'tutor', drills: 'review drills' };
  return {
    title: `${read ? 'Loading' : 'Updating'} your ${command.includes('study_deck') ? 'flashcards' : names[tab]}`,
    tab, detail: read ? 'This is taking longer than usual. The request is still waiting for a response.' : 'Waiting for the app to finish this change.',
    involves: [read ? 'Retrieve the saved material' : 'Apply and save your requested change'],
  };
}

/** A course's name for a one-line receipt: its title up to the first sentence
 * or 60 characters, so a course whose title is its whole goal stays one line. */
export function shortCourseTitle(title: string): string {
  const trimmed = title.trim();
  const sentence = /^(.{12,}?[.!?])\s/.exec(trimmed)?.[1] ?? trimmed;
  return sentence.length > 60 ? `${sentence.slice(0, 59).trimEnd()}…` : sentence;
}

export type StudyActivity = TaskDescription & {
  id: string;
  command: string;
  destination: StudyDestination;
  courseTitle?: string;
  status: 'pending' | 'completed' | 'failed';
  startedAt: number;
  finishedAt?: number;
  error?: string;
};
export const STUDY_ACTIVITY_KEY = ['study-request-activity'] as const;
export const EMPTY_STUDY_ACTIVITY: StudyActivity[] = [];
queryClient.setQueryDefaults(STUDY_ACTIVITY_KEY, { gcTime: Infinity, staleTime: Infinity });

function publish(activity: StudyActivity) {
  queryClient.setQueryData<StudyActivity[]>(STUDY_ACTIVITY_KEY, (current = []) => {
    const next = [...current.filter(item => item.id !== activity.id), activity];
    // Bound receipts, never evict an active request. This is not an execution limit.
    const finished = next.filter(item => item.status !== 'pending').slice(-12);
    return next.filter(item => item.status === 'pending' || finished.includes(item));
  });
}

// A request that ended without doing anything leaves no receipt, pending or not.
function withdraw(id: string) {
  queryClient.setQueryData<StudyActivity[]>(STUDY_ACTIVITY_KEY, (current = []) => current.filter(item => item.id !== id));
}

export function dismissStudyActivity(id?: string) {
  queryClient.setQueryData<StudyActivity[]>(STUDY_ACTIVITY_KEY, (current = []) =>
    current.filter(item => item.status === 'pending' || (id !== undefined && item.id !== id)));
}

type PartialArgs<T> = T extends object ? { [K in keyof T]?: T[K] extends object ? Partial<T[K]> : T[K] } : T;
/** Any command's arguments, each request allowed to be partial: a receipt reads only what it needs. */
export type ActivityArgs = PartialArgs<CommandArgs[CommandName]>;

const text = (value: unknown) => (typeof value === 'string' ? value : undefined);

/** UI receipts for slow IPC requests, not a second store of course/job data.
 * No request payload, source text, answer, or result is retained here. */
export function beginStudyActivity(domain: string, command: string, args?: ActivityArgs) {
  if (!['learning', 'study'].includes(domain) || dedicatedProgress.has(command)) return undefined;
  const object = typeof args === 'object' && args !== null ? args : undefined;
  const request = object && 'request' in object && typeof object.request === 'object' && object.request !== null ? object.request : undefined;
  const requestProgramId = request && 'programId' in request ? text(request.programId) : undefined;
  const requestLessonId = request && 'lessonId' in request ? text(request.lessonId) : undefined;
  const requestModuleId = request && 'moduleId' in request ? text(request.moduleId) : undefined;
  const requestFormId = request && 'formId' in request ? text(request.formId) : undefined;
  const saveOnly = request !== undefined && 'saveOnly' in request && request.saveOnly === true;
  const argsProgramId = object && 'programId' in object ? text(object.programId) : undefined;
  const argsId = object && 'id' in object ? text(object.id) : undefined;
  const description = command === 'submit_learning_diagnostic' && saveOnly
    ? { title: 'Saving your starting-point answers', tab: 'starting_point' as const, detail: 'Waiting for your answers to be saved.', involves: ['Save your answers so you can return to them'] }
    : describe(command);
  const programId = requestProgramId ?? argsProgramId
    ?? (/^(get_learning_(program|plan|memory|.*workspace)|delete_learning_program)$/.test(command) ? argsId : undefined);
  const course = programId ? queryClient.getQueryData<{ summary: { title: string } }>(learningProgramKey(programId)) : undefined;
  const activity: StudyActivity = {
    ...description, id: crypto.randomUUID(), command,
    destination: {
      programId: domain === 'study' ? undefined : programId,
      tab: description.tab,
      lessonId: requestLessonId,
      moduleId: requestModuleId,
      formId: requestFormId,
      flashcards: domain === 'study', deckId: command === 'get_study_deck' ? argsId : undefined,
      ...(description.screen ? { screen: description.screen } : {}),
    },
    courseTitle: course?.summary?.title ? shortCourseTitle(course.summary.title) : undefined,
    status: 'pending', startedAt: Date.now(),
  };
  let visible = false;
  let settled = false;
  // Only delay presentation. There is deliberately no timeout, abort, or retry.
  const timer = setTimeout(() => { visible = true; publish(activity); }, description.quickStart ? 800 : 4000);
  return {
    finish(error?: string, result?: unknown) {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (!visible) return;
      // A closed save or folder dialog wrote nothing; "completed" would say otherwise.
      const outcome = result && typeof result === 'object' && 'outcome' in result ? result.outcome : undefined;
      if (error === undefined && description.withdrawsOn !== undefined && outcome === description.withdrawsOn) {
        withdraw(activity.id);
        return;
      }
      const createsDeck = domain === 'study' && (command.startsWith('generate_') || command === 'create_interview_study_deck');
      const deckId = createsDeck && result && typeof result === 'object' && 'id' in result && typeof result.id === 'string' ? result.id : undefined;
      publish({ ...activity, status: error === undefined ? 'completed' : 'failed', error, finishedAt: Date.now(), destination: deckId ? { ...activity.destination, deckId } : activity.destination });
    },
  };
}

/** apiCall for a Learning or Study command that publishes a receipt when the request is slow. */
export async function studyActivityCall<C extends CommandName>(
  domain: 'learning' | 'study',
  command: C,
  ...args: CommandArgList<C>
): Promise<ApiResult<CommandResults[C]>> {
  const activity = beginStudyActivity(domain, command, args[0]);
  const result = await apiCall(command, ...args);
  if (result.ok) activity?.finish(undefined, result.data);
  else activity?.finish(result.error);
  return result;
}
