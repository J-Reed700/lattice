import type * as Wire from '@/lib/bindings';
import { studyActivityCall } from '@/lib/studyActivity';
import type { CommandArgList, CommandName } from '@/shared/ipc/transport';
import type { ApiResult } from '@/types';

const studyCall = <C extends CommandName>(command: C, ...args: CommandArgList<C>) =>
  studyActivityCall('study', command, ...args);

export const studyApi = {
  /** Builds a comparison table across documents. */
  listStudyDecks: (): Promise<ApiResult<Wire.StudyDeckSummaryDto[]>> =>
    studyCall('list_study_decks'),

  getStudyDeck: (id: string): Promise<ApiResult<Wire.StudyDeckDto>> =>
    studyCall('get_study_deck', { id }),

  generateStudyDeck: (
    request: Wire.GenerateStudyDeckRequestDto,
  ): Promise<ApiResult<Wire.StudyDeckDto>> =>
    studyCall('generate_study_deck', { request }),

  generateConversationStudyDeck: (
    request: Wire.GenerateConversationStudyDeckRequestDto,
  ): Promise<ApiResult<Wire.StudyDeckDto>> =>
    studyCall('generate_conversation_study_deck', { request }),

  reviewStudyCard: (
    request: Wire.ReviewStudyCardRequestDto,
  ): Promise<ApiResult<Wire.StudyCardDto>> =>
    studyCall('review_study_card', { request }),

  deleteStudyDeck: (id: string): Promise<ApiResult<null>> =>
    studyCall('delete_study_deck', { id }),

  /** Sets or clears when a deck must be remembered by, such as an interview. */
  setStudyDeckTarget: (
    request: Wire.SetStudyDeckTargetRequestDto,
  ): Promise<ApiResult<Wire.StudyDeckDto>> =>
    studyCall('set_study_deck_target', { request }),

  /** Turns a ready interview activity's questions and answer guides into a recall deck. */
  createInterviewStudyDeck: (
    request: Wire.CreateInterviewStudyDeckRequestDto,
  ): Promise<ApiResult<Wire.StudyDeckDto>> =>
    studyCall('create_interview_study_deck', { request }),

  /** Creates a blank learner-authored flashcard deck. */
  createStudyDeck: (
    request: Wire.CreateStudyDeckRequestDto,
  ): Promise<ApiResult<Wire.StudyDeckDto>> =>
    studyCall('create_study_deck', { request }),

  /** Adds a learner-authored card directly to an existing deck. */
  addStudyCard: (
    request: Wire.AddStudyCardRequestDto,
  ): Promise<ApiResult<Wire.StudyCardDto>> =>
    studyCall('add_study_card', { request }),

  /** Deletes one card and cascades its review history and edits. */
  deleteStudyCard: (id: string): Promise<ApiResult<null>> =>
    studyCall('delete_study_card', { id }),

  /** Switches a card between question-answer and multiple-choice formats. */
  setStudyCardFormat: (
    request: Wire.SetStudyCardFormatRequestDto,
  ): Promise<ApiResult<Wire.StudyCardDto>> =>
    studyCall('set_study_card_format', { request }),

  /** Pauses or resumes a single card without deleting it. */
  setStudyCardSuspended: (
    request: Wire.SetStudyCardSuspendedRequestDto,
  ): Promise<ApiResult<Wire.StudyCardDto>> =>
    studyCall('set_study_card_suspended', { request }),

  /** Clears a card's review history and resets its schedule to due now. */
  resetStudyCardProgress: (id: string): Promise<ApiResult<Wire.StudyCardDto>> =>
    studyCall('reset_study_card_progress', { id }),
};
