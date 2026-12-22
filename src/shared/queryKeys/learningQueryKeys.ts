import type {
  GetLearningSourceTrustRequestDto,
  GetLearningSourceVersionRequestDto,
  SearchLearningSourcesRequestDto,
  SearchLearningSourcesSemanticallyRequestDto,
} from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';

export const LEARNING_PROGRAMS_KEY = ['learning-programs'] as const;
export const LEARNING_PROGRAM_ROOT = ['learning-program'] as const;
export const learningProgramKey = (id: string) =>
  [...LEARNING_PROGRAM_ROOT, id] as const;
export const learningPlanKey = (programId: string) =>
  ['learning-plan', programId] as const;
export const learningOutlineEvidenceKey = (programId: string, revision: number) =>
  [...learningOutlineEvidencePrefix(programId), revision] as const;
export const learningLessonEvidenceKey = (programId: string, lessonId: string, revision: number) =>
  [...learningLessonEvidencePrefix(programId), lessonId, revision] as const;
export const learningOutlineEvidencePrefix = (programId: string) =>
  ['learning-outline-evidence', programId] as const;
export const learningLessonEvidencePrefix = (programId: string) =>
  ['learning-lesson-evidence', programId] as const;
/** Every course's index status. */
export const LEARNING_COURSE_INDEX_ROOT = ['learning', 'course-index'] as const;
export const learningCourseIndexStatusKey = (programId: string) => [...LEARNING_COURSE_INDEX_ROOT, programId] as const;
/** One course's source library workspace. */
export const learningSourcesKey = (programId: string) => ['learning-sources', programId] as const;
/** One saved source version, read in the source reader. */
export const learningSourceVersionPrefix = (programId: string | undefined) =>
  ['learning-source-version', programId] as const;
export const learningSourceVersionKey = (request: GetLearningSourceVersionRequestDto | null) =>
  [...learningSourceVersionPrefix(request?.programId), request?.sourceId, request?.versionId] as const;
export const learningSourceSearchPrefix = (programId: string | undefined) =>
  ['learning-source-search', programId] as const;
export const learningSourceSearchKey = (request: SearchLearningSourcesRequestDto | null) =>
  [...learningSourceSearchPrefix(request?.programId), request?.query, request?.limit] as const;
export const learningSemanticSourcesPrefix = (programId: string | undefined) =>
  ['learning-semantic-sources', programId] as const;
export const learningSemanticSourcesKey = (request: SearchLearningSourcesSemanticallyRequestDto | null) =>
  [...learningSemanticSourcesPrefix(request?.programId), request?.query, request?.limit] as const;
/** Every study deck query: the deck list, one deck and a deck being generated. */
export const STUDY_DECK_ROOT = ['study'] as const;
export const STUDY_DECKS_KEY = [...STUDY_DECK_ROOT, 'decks'] as const;
export const studyDeckKey = (deckId: string | null) => [...STUDY_DECK_ROOT, 'deck', deckId] as const;
/** The decks being generated, from documents or from a conversation. */
export const STUDY_GENERATION_ROOT = [...STUDY_DECK_ROOT, 'generate'] as const;
export const STUDY_DOCUMENT_GENERATION_KEY = [...STUDY_GENERATION_ROOT, 'documents'] as const;
export const STUDY_CONVERSATION_GENERATION_KEY = [...STUDY_GENERATION_ROOT, 'conversation'] as const;
/** Every course's notebook and memory. */
export const LEARNING_MEMORY_ROOT = ['learning-memory'] as const;
export const learningMemoryKey = (programId: string) => [...LEARNING_MEMORY_ROOT, programId] as const;
export const learningCanvasKey = (programId: string) => ['learning-canvas', programId] as const;
/** Every course's recall cards. */
export const LEARNING_RECALL_ROOT = ['learning-recall-v2'] as const;
export const learningRecallKey = (programId: string) => [...LEARNING_RECALL_ROOT, programId] as const;
export const learningPracticeWorkspaceKey = (programId: string) => ['learning-practice-workspace', programId] as const;
export const learningPracticalWorkspaceKey = (programId: string) => ['learning-practical-workspace', programId] as const;
export const learningPracticeProfileKey = (programId: string) => ['learning-practice-profile', programId] as const;
export const learningPracticeFitKey = (programId: string) => ['learning-practice-fit', programId] as const;
/** The practice items due now, in every course. */
export const LEARNING_PRACTICE_DUE_ROOT = ['learning-practice-due'] as const;
export const learningPracticeDueKey = (programId: string) => [...LEARNING_PRACTICE_DUE_ROOT, programId] as const;
export const learningExerciseSessionsKey = (programId: string) => ['learning-exercise-sessions', programId] as const;
export const learningPracticeBuildJobsKey = (programId: string) => ['learning-practice-build-jobs', programId] as const;
/** Every written practice session. */
export const LEARNING_PRACTICE_SESSION_ROOT = ['learning-practice-session'] as const;
export const learningPracticeSessionKey = (sessionId: string | null) => [...LEARNING_PRACTICE_SESSION_ROOT, sessionId] as const;
export const LEARNING_RUNTIME_CATALOG_KEY = ['learning-runtime-catalog'] as const;
/** The documents of a Space, as the course source picker lists them. */
export const LEARNING_SPACE_DOCUMENTS_ROOT = ['learning-space-documents'] as const;
export const learningSpaceDocumentsKey = (spaceId: string, search: string, limit = 50) =>
  [...LEARNING_SPACE_DOCUMENTS_ROOT, spaceId, search, limit] as const;
/** Outline generation and repair. */
export const LEARNING_GENERATE_OUTLINE_KEY = ['learning-outline-operation', 'generate'] as const;
export const learningRepairOutlineKey = (programId: string) => ['learning-outline-operation', 'repair', programId] as const;
export const LEARNING_OUTLINE_RUNS_KEY = ['learning-outline-runs'] as const;
/** Every lesson quiz, module test and the course exam of one course, with its evidence. */
export const learningQuizOverviewKey = (programId: string) => ['learning-quiz-overview', programId] as const;
/** One quiz form: the runner's answers, then the result. */
export const LEARNING_QUIZ_FORM_ROOT = ['learning-quiz-form'] as const;
export const learningQuizFormKey = (formId: string | null) => [...LEARNING_QUIZ_FORM_ROOT, formId] as const;
/** Every list of course tangents. Under the conversation prefix, so renames reach them too. */
export const LEARNING_TANGENTS_ROOT = conversationKeys.learningTangents;
/** The tangents of every course, as the Library lists them. */
export const LEARNING_ALL_TANGENTS_KEY = [...LEARNING_TANGENTS_ROOT, 'all'] as const;
/** The tangents of one course. */
export const learningCourseTangentsKey = (programId: string) => [...LEARNING_TANGENTS_ROOT, 'course', programId] as const;
/** Every course's list of tutor chats. Under the conversation list prefix, so every list invalidation refreshes them too. */
export const TUTOR_CHATS_ROOT = [...conversationKeys.lists, 'tutor'] as const;
/** The tutor chats of one course. */
export const tutorChatsKey = (programId: string) => [...TUTOR_CHATS_ROOT, programId] as const;

/** Every claim review of every course: a site's trust change reaches them all. */
export const LEARNING_CLAIM_REVIEW_ROOT = ['learning-claim-review'] as const;
export const learningClaimReviewPrefix = (programId: string) =>
  [...LEARNING_CLAIM_REVIEW_ROOT, programId] as const;
export const learningClaimReviewKey = (programId: string, lessonId: string) =>
  [...learningClaimReviewPrefix(programId), lessonId] as const;
export const LEARNING_CHECKER_ACCURACY_KEY = ['learning-checker-accuracy'] as const;
export const learningVerifierAuditKey = (programId: string) => ['learning-verifier-audit', programId] as const;
export const learningLessonAuditPrefix = (programId: string) =>
  ['learning-lesson-audit', programId] as const;
export const learningLessonAuditKey = (programId: string, lessonId: string) =>
  [...learningLessonAuditPrefix(programId), lessonId] as const;
/** Names the deep dive being written for one section, so it is found wherever that section is shown. */
export const learningSectionDeepDiveKey = (programId: string, lessonId: string, sectionIndex: number) =>
  ['lesson-deep-dive', programId, lessonId, sectionIndex] as const;

/** Every source trust read: a site override moves levels in every course. */
export const LEARNING_SOURCE_TRUST_ROOT = ['learning-source-trust'] as const;
export const learningSourceTrustPrefix = (programId: string) =>
  [...LEARNING_SOURCE_TRUST_ROOT, programId] as const;
export const learningSourceTrustKey = (request: GetLearningSourceTrustRequestDto) => [
  ...learningSourceTrustPrefix(request.programId),
  request.sourceIds.join('\n'),
  request.claim?.statement ?? null,
  request.claim?.sourceVersionIds.join('\n') ?? null,
  request.includeImpact,
] as const;
export const LEARNING_SOURCE_TRUST_OVERRIDES_KEY = ['learning-source-trust-overrides'] as const;
export const LEARNING_SOURCE_TRUST_CALIBRATION_KEY = ['learning-source-trust-calibration'] as const;
export const learningCoursePlanKey = (programId: string) => ['learning-course-plan', programId] as const;
export const LEARNING_PORTABILITY_ROOT = ['learning-portability'] as const;
export const learningPortabilityKey = (programId: string) => [...LEARNING_PORTABILITY_ROOT, programId] as const;
