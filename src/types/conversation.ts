/**
 * Conversation Types
 *
 * Type definitions for conversational LLM interactions
 */

import * as z from 'zod/mini';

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

const nonEmptyString = () => z.string().check(z.minLength(1));
const nonNegInt = () => z.number().check(z.int(), z.minimum(0));
const posInt = () => z.number().check(z.int(), z.positive());
const nonNegNumber = () => z.number().check(z.minimum(0));
const unitInterval = () => z.number().check(z.minimum(0), z.maximum(1));

const AnchoredOccurrenceSchema = z.object({
  occurrence: nonNegInt(),
  relation: z.enum(RELATION_VALUES),
  anchors: z.array(z.object({
    exact: z.string(),
    span: z.optional(z.nullable(z.object({
      start: nonNegInt(),
      end: nonNegInt(),
    }))),
  })),
});

/**
 * Zod validation schema for SourceWithMetadata: checks the shape of
 * JSON-deserialized metadata so a malformed entry cannot corrupt state.
 */
export const SourceWithMetadataSchema = z.object({
  documentId: nonEmptyString(),
  chunkId: nonEmptyString(),
  fileName: nonEmptyString(),
  filePath: nonEmptyString(),
  mimeType: nonEmptyString(),
  category: nonEmptyString(),
  // No length caps: this is our own backend's output and React escapes text
  // at any length. A cap here never protected anything — it silently dropped
  // any source that exceeded it, leaving its `[n]` chip dead in the answer.
  content: z.string(),
  excerpt: z.optional(z.string()),
  webSnapshot: z.optional(z.object({
    url: z.string(),
    title: z.nullable(z.string()),
    text: z.string(),
    fetchedAt: z.nullable(z.string()),
    truncated: z.boolean(),
  })),
  highlights: z.optional(z.array(z.string())),
  section: z.optional(z.string()),
  chunkIndex: z.optional(nonNegNumber()),
  pageNumber: z.optional(posInt()),
  fromOcr: z.optional(z.boolean()),
  chunkExcerpts: z.optional(z.array(z.object({
    chunkId: nonEmptyString(),
    excerpt: nonEmptyString(),
    section: z.optional(z.string()),
    chunkIndex: z.optional(nonNegNumber()),
    pageNumber: z.optional(posInt()),
    score: nonNegNumber(),
    highlights: z.optional(z.array(z.string())),
  }))),
  score: nonNegNumber(),
  fileSizeBytes: nonNegNumber(),
  modifiedAt: z.string(), // ISO 8601
  citationId: z.optional(posInt()),
  conversationId: z.optional(z.string()),
  anchoredBy: z.optional(z.array(AnchoredOccurrenceSchema)),
  anchorBase: z.optional(nonNegInt()),
}); // `z.object()` strips unknown keys by default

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
  id: z.string().check(z.regex(/^[0-9a-f]{32}$/)),
  ref: z.string().check(z.regex(/^(?:img|att)-\d+$/)),
  fileName: z.string().check(z.regex(/^[0-9a-f]{32}\.(?:jpg|png|gif|webp)$/)),
  mime: nonEmptyString(),
  width: posInt(),
  height: posInt(),
  byteSize: nonNegInt(),
  caption: z.string(),
  // Becomes a link's href: a scheme other than http(s) would run on click.
  // An attached picture has no source page.
  sourceUrl: z.nullable(z.string().check(z.regex(/^https?:\/\//i))),
  sourceTitle: z.nullable(z.string()),
  origin: z.enum(['wikimedia_commons', 'page', 'attachment']),
  license: z.nullable(z.string()),
  attribution: z.nullable(z.string()),
  /** The file name the reader attached; absent for a found picture. */
  originalName: z.optional(z.nullable(z.string())),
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
  citationIds: z.array(posInt()),
  verdict: z.enum(['supported', 'contradicted', 'unsupported', 'unverified']),
  evidenceQuote: z.optional(z.nullable(z.string())),
  /** The judge's short factual comparison, especially useful for negatives. */
  reason: z.optional(z.nullable(z.string())),
  method: z.enum(['lexical', 'judge', 'quote']),
  /** The judge's probability for `verdict`, when its provider reports one. */
  confidence: z.optional(z.nullable(unitInterval())),
  unverifiedReason: z.optional(z.nullable(z.enum(['judge_failed', 'no_text', 'low_confidence']))),
});

export type ClaimVerdict = z.infer<typeof ClaimVerdictSchema>;

export const MessageVerificationSummarySchema = z.object({
  enabled: z.boolean(),
  /** The answer is persisted; its check is still running in the background. */
  pending: z.optional(z.boolean()),
  /** The app closed, or the wait ran out, before the background check reported. */
  interrupted: z.optional(z.boolean()),
  claimsEvaluated: z.optional(nonNegNumber()),
  supportedClaims: z.optional(nonNegNumber()),
  supportedClaimNotes: z.optional(z.array(z.string())),
  unsupportedClaims: z.optional(z.array(z.string())),
  groundedRatio: z.optional(unitInterval()),
  // Added alongside the LLM claim judge. Absent on messages verified before it
  // existed, so every consumer must tolerate `undefined` rather than read a
  // missing count as zero.
  /** Claims a passage actively refutes. Also present in `unsupportedClaims`. */
  contradictedClaims: z.optional(z.array(z.string())),
  verdictCounts: z.optional(z.object({
    supported: nonNegNumber(),
    contradicted: nonNegNumber(),
    unsupported: nonNegNumber(),
    /** Claims nothing checked. Not counted in `unsupported`. */
    unverified: nonNegNumber(),
  })),
  claimVerdicts: z.optional(z.array(ClaimVerdictSchema)),
  /** Whether any claim in this turn was judged by a model rather than by overlap. */
  judgeUsed: z.optional(z.boolean()),
  groundingMode: z.optional(z.enum(['hybrid', 'strict'])),
  citedOnly: z.optional(z.boolean()),
});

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
  searchedDocuments: nonNegInt(),
  passages: nonNegInt(),
  files: nonNegInt(),
  webPages: z.optional(nonNegInt()),
  scope: z.enum(['vault', 'linked']),
  unavailableReason: z.optional(z.string()),
  kbSufficient: z.optional(z.boolean()),
  kbCorrectiveRetries: z.optional(nonNegInt()),
  kbPlannerSkipped: z.optional(z.boolean()),
  sufficiencyReasons: z.optional(z.array(z.string())),
  focusedDocuments: z.optional(nonNegInt()),
});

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
  url: nonEmptyString(),
  title: z.optional(z.nullable(z.string())),
});

export type TurnStepLink = z.infer<typeof TurnStepLinkSchema>;

export const TurnStepSchema = z.object({
  /** Stable within the turn; a finish event carries the id of its start. */
  id: nonEmptyString(),
  kind: TurnStepKindSchema,
  /** A human sentence, as the activity labels were: "Searching your documents". */
  label: z.string(),
  /** The query, the host, a tool's argument summary. */
  detail: z.optional(z.nullable(z.string())),
  state: z.enum(['running', 'done', 'failed']),
  /** Offset from the start of the turn, not a wall clock. */
  startedAtMs: nonNegInt(),
  /** Absent while the step is still running. Absent is not zero. */
  durationMs: z.optional(z.nullable(nonNegInt())),
  /** What it produced: "8 passages from 3 files", "not enough support: …". */
  result: z.optional(z.nullable(z.string())),
  /** Full reasoning trace emitted for the step, when present. */
  reasoning: z.optional(z.nullable(z.string())),
  /**
   * For a search, the pages it found; for a page read, the page. A read knows
   * its address from the start and a search only at the end, so either event
   * may carry it. Absent on every step that went nowhere on the web.
   */
  links: z.optional(z.array(TurnStepLinkSchema)),
});

export type TurnStep = z.infer<typeof TurnStepSchema>;

/** A model a chat or a role names; mirrors the generated `ModelRef`. */
export const ModelRefSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('local'), model_id: z.string() }),
  z.object({ kind: z.literal('ollama'), model: z.string() }),
  z.object({ kind: z.literal('llama_cpp'), model: z.string() }),
  z.object({
    kind: z.literal('cloud'),
    provider: z.enum(['openai', 'anthropic', 'google']),
    model: z.string(),
  }),
]);

/**
 * The model a turn was pinned to; mirrors the generated `TurnModelDto`.
 * Everything past `id` and `name` is absent on turns recorded before a turn
 * named its model, and `degraded` is set only when it ran on the CPU.
 */
export const TurnModelSchema = z.object({
  id: z.string(),
  name: z.string(),
  model: z.optional(z.nullable(ModelRefSchema)),
  origin: z.optional(z.nullable(
    z.enum(['default', 'chat_override', 'request_override', 'learning_role', 'verifier_role'])
  )),
  provider: z.optional(z.nullable(z.string())),
  contextTokens: z.optional(z.nullable(nonNegInt())),
  degraded: z.optional(z.nullable(z.string())),
  /** Whether the model was shown the turn's pictures; absent on older records. */
  seesImages: z.optional(z.boolean()),
});

export type TurnModel = z.infer<typeof TurnModelSchema>;

type AssertExtends<T extends U, U> = T;
export type AssertModelOriginMatchesTurnModel = AssertExtends<ModelOrigin, NonNullable<TurnModel['origin']>>;
export type AssertTurnModelOriginMatchesBindings = AssertExtends<NonNullable<TurnModel['origin']>, ModelOrigin>;

export const TurnRecordSchema = z.object({
  /** The model that answered **this** turn, which the conversation's may not be. */
  model: z.nullable(TurnModelSchema),
  steps: z.array(TurnStepSchema),
  timing: z.object({
    /** Time to the persisted answer, not to the last token. */
    totalMs: nonNegInt(),
    routerMs: nonNegInt(),
    retrievalMs: nonNegInt(),
    generationMs: nonNegInt(),
    verificationMs: nonNegInt(),
    /** Time inside tool calls — part of `generationMs`, not beside it. */
    toolMs: nonNegInt(),
  }),
  tokens: z.object({
    completion: z.nullable(nonNegInt()),
    contextUsed: z.nullable(nonNegInt()),
  }),
  /**
   * What the router decided and how sure it was. `null` on every turn where no
   * router ran — a forced web search, a closed-book turn, a chat with nothing
   * to route.
   */
  router: z.nullable(z.object({
    action: z.string(),
    confidence: unitInterval(),
    rationale: z.nullable(z.string()),
  })),
});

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
