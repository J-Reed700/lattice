/**
 * Conversation Types
 *
 * Type definitions for conversational LLM interactions
 */

import { z } from 'zod';

import type { CorpusSourceRef } from './corpus';
import type { SearchResult } from './searchResult';
import type {
  CompactionRecordDto,
  ConversationDto,
  ConversationMessageBookmarkDto,
  CreateConversationRequestDto,
  ExplorerFocusDto,
  GitReviewFocusDto,
  ModelOrigin,
  QuoteDto,
  Relation,
  ReplyPieceDto,
  SpaceDocumentDto,
  WebPageDto,
} from '../lib/bindings';

/** How one chip of a reply uses its source: the chip's place among its source's chips, the relation, and the sentences it rests on. */
export interface AnchoredOccurrence {
  occurrence: number;
  relation: Relation;
  anchors: QuoteDto[];
}

/**
 * SourceWithMetadata - Rich source metadata for citations
 *
 * Contains all metadata needed to render citation tooltips and
 * enable click-to-view functionality.
 */
export interface SourceWithMetadata {
  documentId: string;
  /**
   * Explicit positive vault document ID when this source corresponds to a real
   * indexed document in the library, or `null` when `documentId` is synthetic
   * (e.g. `web:...`, `course:...`, raw file paths, or passage IDs).
   */
  vaultDocumentId?: string | null;
  chunkId: string;
  fileName: string;
  filePath: string;
  mimeType: string;
  category: string;
  content: string;
  excerpt?: string;
  /** Immutable text captured when this web page was cited. */
  webSnapshot?: {
    url: string;
    title: string | null;
    text: string;
    fetchedAt: string | null;
    truncated: boolean;
  };
  highlights?: string[];
  section?: string;
  chunkIndex?: number;
  pageNumber?: number;
  /** Read off a scanned page by OCR, so it may hold recognition errors. */
  fromOcr?: boolean;
  chunkExcerpts?: SourceChunkExcerpt[];
  score: number;
  fileSizeBytes: number;
  modifiedAt: string;
  /**
   * The number the model was told to cite this source as — the `n` in `[n]`.
   *
   * Resolve footnotes by this value, never by array position: the backend's
   * prompt and this list are built by different pipelines, so position only
   * happened to agree when every document contributed exactly one chunk.
   */
  citationId?: number;
  /** Originating conversation ID when opened outside the active chat thread. */
  conversationId?: string;
  /**
   * How each of this source's chips in the drawn text uses it, for the chips that say.
   * Look an entry up by `occurrence` (the chip's `data-cite-at`), never by position.
   */
  anchoredBy?: AnchoredOccurrence[];
  /** The byte of the saved version where the text this source shows begins; absent means 0. */
  anchorBase?: number;
  /** Capability-gated reference when opened from a unified CorpusSource. */
  corpusRef?: CorpusSourceRef;
}

export interface SourceChunkExcerpt {
  chunkId: string;
  excerpt: string;
  section?: string;
  chunkIndex?: number;
  pageNumber?: number;
  score: number;
  highlights?: string[];
}

const RELATION_VALUES = [
  'quotes',
  'restates',
  'summarizes',
  'infers',
  'agrees',
  'backs',
  'cites',
  'contradicts',
] as const;

const AnchoredOccurrenceSchema = z.object({
  occurrence: z.number().int().min(0),
  relation: z.enum(RELATION_VALUES),
  anchors: z.array(z.object({
    exact: z.string(),
    span: z.object({
      start: z.number().int().min(0),
      end: z.number().int().min(0),
    }).nullable().optional(),
  })),
});

/**
 * Zod validation schema for SourceWithMetadata: checks the shape of
 * JSON-deserialized metadata so a malformed entry cannot corrupt state.
 */
export const SourceWithMetadataSchema = z.object({
  documentId: z.string().min(1),
  vaultDocumentId: z.string().nullable().optional(),
  chunkId: z.string().min(1),
  fileName: z.string().min(1),
  filePath: z.string().min(1),
  mimeType: z.string().min(1),
  category: z.string().min(1),
  // No length caps: this is our own backend's output and React escapes text
  // at any length. A cap here never protected anything — it silently dropped
  // any source that exceeded it, leaving its `[n]` chip dead in the answer.
  content: z.string(),
  excerpt: z.string().optional(),
  webSnapshot: z.object({
    url: z.string(),
    title: z.string().nullable(),
    text: z.string(),
    fetchedAt: z.string().nullable(),
    truncated: z.boolean(),
  }).optional(),
  highlights: z.array(z.string()).optional(),
  section: z.string().optional(),
  chunkIndex: z.number().min(0).optional(),
  pageNumber: z.number().int().min(1).optional(),
  fromOcr: z.boolean().optional(),
  chunkExcerpts: z.array(z.object({
    chunkId: z.string().min(1),
    excerpt: z.string().min(1),
    section: z.string().optional(),
    chunkIndex: z.number().min(0).optional(),
    pageNumber: z.number().int().min(1).optional(),
    score: z.number().finite().min(0),
    highlights: z.array(z.string()).optional(),
  })).optional(),
  score: z.number().finite().min(0),
  fileSizeBytes: z.number().min(0),
  modifiedAt: z.string(), // ISO 8601
  citationId: z.number().int().min(1).optional(),
  conversationId: z.string().optional(),
  anchoredBy: z.array(AnchoredOccurrenceSchema).optional(),
  anchorBase: z.number().int().min(0).optional(),
  corpusRef: z.object({
    sourceId: z.string().min(1),
    entryPath: z.string().min(1),
    rootPath: z.string().nullable().optional(),
    line: z.number().int().min(1).nullable().optional(),
    canOpenInExplorer: z.boolean().optional(),
    canRevealInFileManager: z.boolean().optional(),
  }).optional(),
}).strip(); // Ignore additive fields from newer persisted metadata versions

/**
 * Validate an array of sources.
 */
export const SourcesArraySchema = z.array(SourceWithMetadataSchema);

/**
 * A picture an answer shows or a reader attached, mirroring `ChatImageDto`.
 * The answer's Markdown names a found picture by `ref` (`![caption](img-1)`);
 * an attached one is `att-1…`. The file is served from the `lattice-image`
 * scheme under `fileName`, never from the web.
 */
export const ChatImageSchema = z.object({
  id: z.string().regex(/^[0-9a-f]{32}$/),
  ref: z.string().regex(/^(?:img|att)-\d+$/),
  fileName: z.string().regex(/^[0-9a-f]{32}\.(?:jpg|png|gif|webp)$/),
  mime: z.string().min(1),
  width: z.number().int().positive(),
  height: z.number().int().positive(),
  byteSize: z.number().int().min(0),
  caption: z.string(),
  // Becomes a link's href: a scheme other than http(s) would run on click.
  // An attached picture has no source page.
  sourceUrl: z.string().regex(/^https?:\/\//i).nullable(),
  sourceTitle: z.string().nullable(),
  origin: z.enum(['wikimedia_commons', 'page', 'attachment']),
  license: z.string().nullable(),
  attribution: z.string().nullable(),
  /** The file name the reader attached; absent for a found picture. */
  originalName: z.string().nullable().optional(),
});

export type ChatImage = z.infer<typeof ChatImageSchema>;

/**
 * One claim and how it was checked.
 *
 * `method` says which pass produced the verdict: `lexical` is stemmed token
 * overlap against the cited passage, `judge` is an LLM entailment decision,
 * and `quote` means the quoted words were looked for in the passage.
 * Treat them as different strengths of evidence, not the same verdict.
 *
 * `unverified` means the claim did not earn a finding — the judge ran out of
 * time, failed, lacked enough confidence, or the cited page had no archived
 * text (`unverifiedReason`). It is not "unsupported": the claim was not found
 * wanting, it was not checked strongly enough.
 */
export const ClaimVerdictSchema = z.object({
  sentence: z.string(),
  citationIds: z.array(z.number().int().min(1)),
  verdict: z.enum(['supported', 'contradicted', 'unsupported', 'unverified']),
  evidenceQuote: z.string().nullable().optional(),
  /** The judge's short factual comparison, especially useful for negatives. */
  reason: z.string().nullable().optional(),
  method: z.enum(['lexical', 'judge', 'quote']),
  /** The judge's probability for `verdict`, when its provider reports one. */
  confidence: z.number().min(0).max(1).nullable().optional(),
  unverifiedReason: z.enum(['judge_failed', 'no_text', 'low_confidence']).nullable().optional(),
}).strip();

export type ClaimVerdict = z.infer<typeof ClaimVerdictSchema>;

export const MessageVerificationSummarySchema = z.object({
  enabled: z.boolean(),
  /** The answer is persisted; its check is still running in the background. */
  pending: z.boolean().optional(),
  /** The app closed, or the wait ran out, before the background check reported. */
  interrupted: z.boolean().optional(),
  claimsEvaluated: z.number().min(0).optional(),
  supportedClaims: z.number().min(0).optional(),
  supportedClaimNotes: z.array(z.string()).optional(),
  unsupportedClaims: z.array(z.string()).optional(),
  groundedRatio: z.number().min(0).max(1).optional(),
  // Added alongside the LLM claim judge. Absent on messages verified before it
  // existed, so every consumer must tolerate `undefined` rather than read a
  // missing count as zero.
  /** Claims a passage actively refutes. Also present in `unsupportedClaims`. */
  contradictedClaims: z.array(z.string()).optional(),
  verdictCounts: z.object({
    supported: z.number().min(0),
    contradicted: z.number().min(0),
    unsupported: z.number().min(0),
    /** Claims nothing checked. Not counted in `unsupported`. */
    unverified: z.number().min(0),
  }).strip().optional(),
  claimVerdicts: z.array(ClaimVerdictSchema).optional(),
  /** Whether any claim in this turn was judged by a model rather than by overlap. */
  judgeUsed: z.boolean().optional(),
  groundingMode: z.enum(['hybrid', 'strict']).optional(),
  citedOnly: z.boolean().optional(),
}).strip();

export type MessageVerificationSummary = z.infer<typeof MessageVerificationSummarySchema>;

/**
 * Type inference from validated schema
 */
export type ValidatedSources = z.infer<typeof SourcesArraySchema>;

/**
 * Message status for optimistic UI
 */
export type MessageStatus = 'pending' | 'processing' | 'completed' | 'failed';

export type TurnMode = 'auto' | 'followup' | 'query';

export interface ToolPreferences {
  knowledgeBase: boolean;
  webSearch: boolean;
  strictSources?: boolean;
  deepResearchMode?: boolean;
  followupMode?: boolean;
  turnMode?: TurnMode;
  enabledTools?: string[];
  /**
   * Documents this chat is pinned to; `[]` or absent means the whole space.
   *
   * The backend intersects these with the conversation's space scope before
   * anything reads them, so naming a document from another space narrows the
   * turn to nothing rather than reaching outside. A request can only ever
   * narrow what a chat may read.
   */
  focusDocumentIds?: string[];
  /**
   * What the Explorer has open: the file and the selected lines. Sent only by
   * a conversation bound to a folder; the backend checks it against that
   * conversation's stored root and ignores it otherwise.
   */
  explorerFocus?: ExplorerFocusDto | null;
  /**
   * What Review has on screen: the column in focus, the lines picked and the
   * columns shown. Sent only by a conversation bound to a review; the backend
   * drops it when it names a round other than the latest.
   */
  gitReviewFocus?: GitReviewFocusDto | null;
}

/**
 * One document a chat in a space may read — what `@` offers in the composer.
 *
 * Comes from the same allow-list retrieval derives its scope from, so the
 * picker can never name a file the turn would then fail to search.
 */
export type SpaceDocument = SpaceDocumentDto;

/**
 * A web page as the app read it: the article text the model was given, not the
 * search engine's one-line snippet.
 *
 * Served from the page cache, so opening a cited article costs no request when
 * the turn that cited it already read it.
 */
export type WebPage = WebPageDto;

type ConversationRequired = 'id' | 'title' | 'updatedAt';

/** The generated conversation with its optional fields left optional, plus the loaded messages. */
export type Conversation = Pick<ConversationDto, ConversationRequired> &
  Partial<Omit<ConversationDto, ConversationRequired>> & {
    messages?: ConversationMessage[];
  };

export interface ConversationMessage {
  id: string;
  conversationId: string;
  role: string;
  content: string;
  tokens: number;
  createdAt: string;
  status: MessageStatus;
  metadata?: string | null;
  /** Human-readable failure reason extracted from `metadata.error`, when failed. */
  error?: string;
  sources?: SourceWithMetadata[];
  /** The reply as pieces, text and references in reply order. An assistant message has one. */
  reply?: ReplyPieceDto[] | null;
}

/**
 * A compaction record: the oldest messages of a conversation folded into an
 * LLM summary. The original messages stay in the history for display; only
 * the LLM context switches to the summary from here on.
 */
export type CompactionRecord = CompactionRecordDto;

export type ConversationMessageBookmark = ConversationMessageBookmarkDto;

export interface ConversationalAnswer {
  answer: string;
  sources: SearchResult[];
  conversationId: string;
  messageCount: number;
  totalTokens: number;
}

export type CreateConversationParams = CreateConversationRequestDto;

export interface AskQuestionParams {
  question: string;
  maxResults?: number;
}

export interface StreamChunk {
  content: string;
  isComplete: boolean;
}

/**
 * Optimistic message for immediate UI feedback
 *
 * Temporary message shown to user while backend processes the request.
 * Replaced by real ConversationMessage when backend responds.
 */
export interface OptimisticMessage {
  /** Identifies this turn when reconciling a persisted failed question. */
  requestId?: string;
  /** Temporary ID (crypto.randomUUID()) */
  tempId: string;
  /** Conversation ID this message belongs to */
  conversationId: string;
  /** Message content */
  content: string;
  /** Message role */
  role: 'user' | 'assistant';
  /** Current status */
  status: MessageStatus;
  /** Creation timestamp */
  createdAt: string;
  /** Error message if status='failed' */
  error?: string;
  /** Pictures found for this answer while it streams, merged by `ref`. */
  images?: ChatImage[];
  /** The answer so far as pieces: streamed text and references, in reply order. */
  reply?: ReplyPieceDto[];
  /** Original send options, retained when the unsaved question needs retrying. */
  retryContext?: {
    toolPreferences?: ToolPreferences;
    attachmentNames?: string[];
    attachmentDocumentIds?: string[];
    attachmentImages?: ChatImage[];
  };
}

/**
 * Type guard to check if message is optimistic (temporary)
 */
export function isOptimistic(message: DisplayMessage): message is OptimisticMessage {
  return 'tempId' in message;
}

/**
 * Union type for displaying messages (real or optimistic)
 */
export type DisplayMessage = ConversationMessage | OptimisticMessage;

/**
 * Retrieval trace for one assistant turn.
 *
 * `searchedDocuments` is the size of the set the backend's hard space-scope
 * filter actually allowed — not the size of the corpus. An absent trace means
 * retrieval did not run; it never means zeros.
 */
export interface RetrievalTrace {
  searchedDocuments: number;
  /** Passages from documents in the vault. Web results are not counted here. */
  passages: number;
  /** Documents in the vault. Web results are `webPages`, never files. */
  files: number;
  /**
   * Web pages carried into the answer.
   *
   * Counted apart from `files` because they are not the user's documents:
   * folding them in made a web-only answer in an empty space report that it had
   * read ten files, which reads as a scope leak rather than a working search.
   */
  webPages?: number;
  scope: 'vault' | 'linked';
  /** Why the knowledge base could not be searched, straight from the backend. */
  unavailableReason?: string;
  // Added alongside the post-rerank sufficiency check. Absent on every trace
  // persisted before it existed, so an absent verdict means "not judged" and
  // never "insufficient".
  /** The post-rerank sufficiency verdict, after any corrective pass. */
  kbSufficient?: boolean;
  /** Replanned retrieval passes that ran. Capped at one per turn. */
  kbCorrectiveRetries?: number;
  /** True when a short follow-up reused the last topic and skipped the planner. */
  kbPlannerSkipped?: boolean;
  /** Stable verdict codes (`low_term_coverage`, …), not prose. */
  sufficiencyReasons?: string[];
  /**
   * How many documents this turn was pinned to, when it was pinned at all.
   *
   * The count *after* the intersection with the space scope, so `0` means the
   * request named documents this chat cannot reach and the turn searched
   * nothing — never that it fell back to the whole space.
   */
  focusedDocuments?: number;
}

export const RetrievalTraceSchema = z.object({
  searchedDocuments: z.number().int().min(0),
  passages: z.number().int().min(0),
  files: z.number().int().min(0),
  webPages: z.number().int().min(0).optional(),
  scope: z.enum(['vault', 'linked']),
  unavailableReason: z.string().optional(),
  kbSufficient: z.boolean().optional(),
  kbCorrectiveRetries: z.number().int().min(0).optional(),
  kbPlannerSkipped: z.boolean().optional(),
  sufficiencyReasons: z.array(z.string()).optional(),
  focusedDocuments: z.number().int().min(0).optional(),
}).strip();

/**
 * What a turn did, step by step.
 *
 * The same structure is streamed while the turn runs and persisted when it
 * ends, so the timeline under a finished answer is the list the reader watched
 * tick past. An absent record means "not recorded" — every answer written
 * before this existed has none — and never an empty turn.
 */
export const TurnStepKindSchema = z.enum([
  /** Not work: the turn was asked to research. See `TurnStepKind::DeepResearch`. */
  'deep_research',
  'route',
  'plan',
  'search_documents',
  'sufficiency',
  'corrective_search',
  'web_search',
  'read_page',
  'wiki',
  'open_document',
  'find_image',
  'tool',
  'generate',
  'verify',
  'retry',
]);

export type TurnStepKind = z.infer<typeof TurnStepKindSchema>;

export const TurnStepLinkSchema = z.object({
  url: z.string().min(1),
  title: z.string().nullable().optional(),
}).strip();

export type TurnStepLink = z.infer<typeof TurnStepLinkSchema>;

export const TurnStepSchema = z.object({
  /** Stable within the turn; a finish event carries the id of its start. */
  id: z.string().min(1),
  kind: TurnStepKindSchema,
  /** A human sentence, as the activity labels were: "Searching your documents". */
  label: z.string(),
  /** The query, the host, a tool's argument summary. */
  detail: z.string().nullable().optional(),
  state: z.enum(['running', 'done', 'failed']),
  /** Offset from the start of the turn, not a wall clock. */
  startedAtMs: z.number().int().min(0),
  /** Absent while the step is still running. Absent is not zero. */
  durationMs: z.number().int().min(0).nullable().optional(),
  /** What it produced: "8 passages from 3 files", "not enough support: …". */
  result: z.string().nullable().optional(),
  /** Full reasoning trace emitted for the step, when present. */
  reasoning: z.string().nullable().optional(),
  /**
   * For a search, the pages it found; for a page read, the page. A read knows
   * its address from the start and a search only at the end, so either event
   * may carry it. Absent on every step that went nowhere on the web.
   */
  links: z.array(TurnStepLinkSchema).optional(),
}).strip();

export type TurnStep = z.infer<typeof TurnStepSchema>;

/** A model a chat or a role names; mirrors the generated `ModelRef`. */
export const ModelRefSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('local'), model_id: z.string() }).strip(),
  z.object({ kind: z.literal('ollama'), model: z.string() }).strip(),
  z.object({ kind: z.literal('llama_cpp'), model: z.string() }).strip(),
  z.object({
    kind: z.literal('cloud'),
    provider: z.enum(['openai', 'anthropic', 'google']),
    model: z.string(),
  }).strip(),
]);

/**
 * The model a turn was pinned to; mirrors the generated `TurnModelDto`.
 * Everything past `id` and `name` is absent on turns recorded before a turn
 * named its model, and `degraded` is set only when it ran on the CPU.
 */
export const TurnModelSchema = z.object({
  id: z.string(),
  name: z.string(),
  model: ModelRefSchema.nullable().optional(),
  origin: z
    .enum(['default', 'chat_override', 'request_override', 'learning_role', 'verifier_role'])
    .nullable()
    .optional(),
  provider: z.string().nullable().optional(),
  contextTokens: z.number().int().min(0).nullable().optional(),
  degraded: z.string().nullable().optional(),
  /** Whether the model was shown the turn's pictures; absent on older records. */
  seesImages: z.boolean().optional(),
}).strip();

export type TurnModel = z.infer<typeof TurnModelSchema>;

type AssertExtends<T extends U, U> = T;
export type AssertModelOriginMatchesTurnModel = AssertExtends<ModelOrigin, NonNullable<TurnModel['origin']>>;
export type AssertTurnModelOriginMatchesBindings = AssertExtends<NonNullable<TurnModel['origin']>, ModelOrigin>;

export const TurnRecordSchema = z.object({
  /** The model that answered **this** turn, which the conversation's may not be. */
  model: TurnModelSchema.nullable(),
  steps: z.array(TurnStepSchema),
  timing: z.object({
    /** Time to the persisted answer, not to the last token. */
    totalMs: z.number().int().min(0),
    routerMs: z.number().int().min(0),
    retrievalMs: z.number().int().min(0),
    generationMs: z.number().int().min(0),
    verificationMs: z.number().int().min(0),
    /** Time inside tool calls — part of `generationMs`, not beside it. */
    toolMs: z.number().int().min(0),
  }).strip(),
  tokens: z.object({
    completion: z.number().int().min(0).nullable(),
    contextUsed: z.number().int().min(0).nullable(),
  }).strip(),
  /**
   * What the router decided and how sure it was. `null` on every turn where no
   * router ran — a forced web search, a closed-book turn, a chat with nothing
   * to route.
   */
  router: z.object({
    action: z.string(),
    confidence: z.number().min(0).max(1),
    rationale: z.string().nullable(),
  }).strip().nullable(),
}).strip();

export type TurnRecord = z.infer<typeof TurnRecordSchema>;

/** Where in a file a cited passage lives, and how to find it again. */
export interface PassageLocator {
  /** The chunk text as sent in the citation payload. */
  text: string;
  /** Ordinal of the chunk in the document, when known. */
  chunkIndex?: number;
  pageNumber?: number;
  /** 1-based PDF page, only when already resolved. */
  page?: number;
  /** Terms to sub-highlight inside the located passage. */
  highlights?: string[];
  /** Display label: "p. 12", "12:40–13:05", "§ Methods". */
  label?: string;
  /** Identity for the resolved-location memo. */
  chunkId?: string;
}

/**
 * How confidently a passage was located in the open file.
 *
 * `approximate` is shown to the user as such — a scroll position derived from
 * the chunk ordinal is a guess, and the UI says so rather than implying the
 * highlight is where the passage really is.
 */
export type PassageMatchTier = 'exact' | 'approximate' | 'none';
