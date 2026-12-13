import type { Page } from '@playwright/test';
import type {
  AnchorDto,
  CodeAnchorDto,
  CodeTangentSummaryDto,
  CommentDto,
  ComparisonSpecDto,
  ConversationDto,
  ConversationTangentDto,
  DiscussionDto,
  ExplorerFileDto,
  ExplorerFolderDto,
  FileChangeDto,
  FileChangeListDto,
  FileDiffDto,
  FileSideDto,
  FilterDto,
  GitRepositoryDto,
  GitReviewDto,
  GitReviewSummaryDto,
  HiddenCountDto,
  MessageDto,
  PresetDto,
  RefreshOutcomeDto,
  RepositorySettingsDto,
  SaveOutcomeDto,
  TextDiffDto,
} from '../../src/lib/bindings';
import { makeAppSettings } from '../../src/tests/fixtures/appSettings';
import { installShell, STAMP, type ShellBackend } from './shell';
import { serveCommands, type Fixture, type MockArgs } from './tauri';

export const REPO_ROOT = '/fixtures/lattice-demo';
export const AUTH_PATH = 'src/auth.ts';
export const ROUTER_PATH = 'src/router.ts';
export const REVIEW_ID = 'rev-1';
export const SUGGESTION_DISCUSSION_ID = 'disc-suggestion';

const AUTH_BASE = [
  'export interface Session {',
  '  userId: string;',
  '  ttlSeconds: number;',
  '}',
  '',
  'export function createSession(userId: string): Session {',
  '  return { userId, ttlSeconds: 300 };',
  '}',
  '',
].join('\n');

const AUTH_HEAD = [
  'export interface Session {',
  '  userId: string;',
  '  ttlSeconds: number;',
  '}',
  '',
  'export function createSession(userId: string): Session {',
  '  const ttlSeconds = 600;',
  '  return { userId, ttlSeconds };',
  '}',
  '',
].join('\n');

const ROUTER_BASE = [
  'export const ROUTES = [',
  "  '/home',",
  "  '/explorer',",
  '] as const;',
  '',
  'export function isKnownRoute(path: string): boolean {',
  '  return ROUTES.includes(path as (typeof ROUTES)[number]);',
  '}',
  '',
].join('\n');

const ROUTER_HEAD = [
  'export const ROUTES = [',
  "  '/home',",
  "  '/explorer',",
  "  '/review',",
  '] as const;',
  '',
  'export function isKnownRoute(path: string): boolean {',
  '  return ROUTES.includes(path as (typeof ROUTES)[number]);',
  '}',
  '',
].join('\n');

interface DiskFile {
  path: string;
  language: string | null;
  base: string;
  head: string;
  diskText: string;
  fingerprint: string;
  version: number;
  viewed: FileChangeDto['viewed'];
}

function splitLines(text: string): string[] {
  if (text === '') return [];
  const trimmed = text.endsWith('\n') ? text.slice(0, -1) : text;
  return trimmed.split('\n');
}

function makeSide(text: string): FileSideDto {
  return {
    text,
    binary: false,
    tooLarge: false,
    lossy: false,
    lfs: false,
    lineEnding: 'lf',
    lineCount: splitLines(text).length,
    size: Buffer.byteLength(text, 'utf8'),
  };
}

/** Builds a single-block diff that satisfies `changesToCm`'s line-accounting invariant. */
function buildTextDiff(oldText: string, newText: string): TextDiffDto {
  const oldLines = splitLines(oldText);
  const newLines = splitLines(newText);
  let prefix = 0;
  while (prefix < oldLines.length && prefix < newLines.length && oldLines[prefix] === newLines[prefix]) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < oldLines.length - prefix &&
    suffix < newLines.length - prefix &&
    oldLines[oldLines.length - 1 - suffix] === newLines[newLines.length - 1 - suffix]
  ) {
    suffix += 1;
  }
  const oldCount = oldLines.length - prefix - suffix;
  const newCount = newLines.length - prefix - suffix;
  if (oldCount === 0 && newCount === 0) {
    return { changes: [], added: 0, removed: 0, whitespaceOnly: false };
  }
  return {
    changes: [{ old: { start: prefix + 1, count: oldCount }, new: { start: prefix + 1, count: newCount }, inline: [] }],
    added: newCount,
    removed: oldCount,
    whitespaceOnly: false,
  };
}

function quoteFromText(text: string, startLine: number, lineCount: number): string[] {
  const lines = splitLines(text);
  return lines.slice(Math.max(0, startLine - 1), Math.max(0, startLine - 1) + Math.max(1, lineCount));
}

export interface GitReviewFixtureOptions {
  /** Pre-seed an existing review so tests can open `/review?review=rev-1` directly or via Recent reviews. */
  seedReview?: boolean;
}

/** Stateful Tauri IPC fixture for Review, Code Tangents, and Edit Mode journeys. */
export async function installGitReviewFixture(page: Page, options: GitReviewFixtureOptions = {}) {
  const { seedReview = true } = options;
  const shell = await installShell(page);

  const settings = makeAppSettings();
  settings.llm.provider = 'auto';
  settings.llm.llamaCpp.model = 'qwen-test.gguf';

  let now = 1_760_000_000_000;
  const tick = () => {
    now += 1000;
    return now;
  };

  let sequence = 1;
  let nextDiscussionId = 1;
  let nextCommentId = 10;
  let nextConversationId = 1;
  let nextTangentId = 1;

  const files = new Map<string, DiskFile>([
    [
      AUTH_PATH,
      {
        path: AUTH_PATH,
        language: 'typescript',
        base: AUTH_BASE,
        head: AUTH_HEAD,
        diskText: AUTH_HEAD,
        fingerprint: 'fp-auth-1',
        version: 1,
        viewed: 'no',
      },
    ],
    [
      ROUTER_PATH,
      {
        path: ROUTER_PATH,
        language: 'typescript',
        base: ROUTER_BASE,
        head: ROUTER_HEAD,
        diskText: ROUTER_HEAD,
        fingerprint: 'fp-router-1',
        version: 1,
        viewed: 'no',
      },
    ],
  ]);

  const repository: GitRepositoryDto = {
    root: REPO_ROOT,
    name: 'lattice-demo',
    head: { kind: 'branch', name: 'feat/review-polish', commit: 'a'.repeat(40) },
    defaultBranch: 'main',
    detectedDefaultBranch: 'main',
    objectFormat: 'sha1',
  };

  const explorerFolders: ExplorerFolderDto[] = [
    {
      root: REPO_ROOT,
      name: 'lattice-demo',
      pinned: false,
      exists: true,
      addedAt: STAMP,
      lastOpenedAt: STAMP,
      threadCount: 1,
      instructions: null,
      spaceId: 'space_general',
      lastThreadId: null,
      index: {
        state: 'indexed',
        filesTotal: 2,
        filesIndexed: 2,
        passagesTotal: 4,
        passagesEmbedded: 4,
        bytes: 512,
        indexRoot: null,
        etaSeconds: null,
        message: null,
      },
    },
  ];

  const repoSettings: RepositorySettingsDto = {
    root: REPO_ROOT,
    defaultBase: 'main',
    generatedGlobs: [],
    lastPresetId: null,
  };

  const presets: PresetDto[] = [];

  const discussions: DiscussionDto[] = [
    {
      id: SUGGESTION_DISCUSSION_ID,
      anchor: {
        snapshotId: 's1',
        side: 'head',
        path: AUTH_PATH,
        startLine: 7,
        lineCount: 1,
      },
      anchorStatus: 'current',
      quoted: ['  const ttlSeconds = 600;'],
      state: 'open',
      comments: [
        {
          id: 'c-suggestion-1',
          author: 'user',
          kind: 'must_fix',
          body: 'Bump the default session TTL to 15 minutes.',
          suggestion: '  const ttlSeconds = 900;',
          status: 'posted',
          conversationId: null,
          sentAt: null,
          createdAt: now,
          editedAt: null,
          forgeAuthor: null,
          forgeUrl: null,
          publishState: 'local',
          publishError: null,
        },
      ],
      createdAt: now,
      updatedAt: now,
      origin: 'local',
      forgeUrl: null,
    },
  ];

  const reviewThreads: Fixture<ConversationDto>[] = [
    {
      id: 'conv-review-1',
      title: 'Review chat',
      spaceId: 'space_general',
      isArchived: false,
      createdAt: STAMP,
      updatedAt: STAMP,
      messageCount: 0,
      totalTokens: 0,
      modelChoice: { kind: 'default' },
      explorerRoot: REPO_ROOT,
      reviewId: REVIEW_ID,
    },
  ];

  const messagesByConversation = new Map<string, Fixture<MessageDto>[]>();
  const codeTangents: ConversationTangentDto[] = [];

  const state = {
    picker: REPO_ROOT as string | null,
    reviewExists: seedReview,
    comparison: { mode: 'uncommitted', untracked: true } as ComparisonSpecDto,
    title: 'Uncommitted changes',
    reviewState: 'open' as GitReviewDto['state'],
    staleFiles: false,
    files,
    discussions,
    codeTangents,
    watched: [] as string[],
  };

  const currentSnapshotId = () => `s${sequence}`;

  const totals = () => {
    let added = 0;
    let removed = 0;
    for (const file of files.values()) {
      const diff = buildTextDiff(file.base, file.head);
      added += diff.added;
      removed += diff.removed;
    }
    const openDiscussions = discussions.filter((entry) => entry.state === 'open').length;
    const draftComments = discussions.flatMap((entry) => entry.comments).filter((comment) => comment.status === 'draft').length;
    return { added, removed, openDiscussions, draftComments };
  };

  const buildReview = (): GitReviewDto => {
    const { added, removed, openDiscussions, draftComments } = totals();
    return {
      id: REVIEW_ID,
      root: REPO_ROOT,
      title: state.title,
      comparison: state.comparison,
      state: state.reviewState,
      latestSequence: sequence,
      filesChanged: files.size,
      added,
      removed,
      statsComplete: true,
      openDiscussions,
      draftComments,
      unsentComments: 0,
      updatedAt: now,
      snapshot: {
        id: currentSnapshotId(),
        sequence,
        baseCommit: null,
        mergeBase: null,
        headKind: 'worktree',
        headCommit: null,
        createdAt: now,
        truncated: false,
      },
      staleness: {
        stale: state.staleFiles,
        headMoved: false,
        filesChanged: state.staleFiles,
        newCommits: null,
      },
      changeRequest: null,
      source: 'local',
    };
  };

  const buildReviewSummary = (): GitReviewSummaryDto => {
    const { snapshot: _snapshot, staleness: _staleness, ...summary } = buildReview();
    return summary;
  };

  const toFileChangeDto = (file: DiskFile): FileChangeDto => {
    const diff = buildTextDiff(file.base, file.head);
    const openDiscussions = discussions.filter((entry) => entry.anchor.path === file.path && entry.state === 'open').length;
    return {
      path: file.path,
      oldPath: null,
      status: 'modified',
      similarity: null,
      oldBlob: '1'.repeat(40),
      newBlob: '2'.repeat(40),
      oldMode: null,
      newMode: null,
      added: diff.added,
      removed: diff.removed,
      binary: false,
      generated: null,
      whitespaceOnly: diff.whitespaceOnly,
      language: file.language,
      viewed: file.viewed,
      openDiscussions,
    };
  };

  const filterFiles = (snapshotId: string, filter: FilterDto | undefined): FileChangeListDto => {
    const all = [...files.values()].map(toFileChangeDto);
    const hiddenCounts = new Map<string, number>();
    const hide = (reason: string) => hiddenCounts.set(reason, (hiddenCounts.get(reason) ?? 0) + 1);
    const shown: FileChangeDto[] = [];
    const pathNeedle = filter?.pathText?.trim().toLowerCase() ?? '';
    for (const file of all) {
      if (filter?.statuses && filter.statuses.length > 0 && !filter.statuses.includes(file.status)) {
        hide('status');
        continue;
      }
      if (pathNeedle && !file.path.toLowerCase().includes(pathNeedle)) {
        hide('pathText');
        continue;
      }
      if (filter?.languages && filter.languages.length > 0 && (!file.language || !filter.languages.includes(file.language))) {
        hide('language');
        continue;
      }
      if (filter?.hideViewed && file.viewed === 'yes') {
        hide('viewed');
        continue;
      }
      if (filter?.withDiscussionsOnly && !discussions.some((entry) => entry.anchor.path === file.path)) {
        hide('noDiscussions');
        continue;
      }
      if (filter?.withUnresolvedOnly && file.openDiscussions === 0) {
        hide('noUnresolved');
        continue;
      }
      shown.push(file);
    }
    const hiddenBy: HiddenCountDto[] = [...hiddenCounts.entries()].map(([reason, count]) => ({ reason, count }));
    return { snapshotId, files: shown, total: all.length, hiddenBy, truncated: false };
  };

  await serveCommands(page, () => ({
    get_settings: () => settings,
    'dialog|open': () => state.picker,
    explorer_folders_list: () => ({ home: '/fixtures', folders: explorerFolders }),
    explorer_folder_set_last_thread: (args) => {
      const folder = explorerFolders.find((item) => item.root === args.root);
      if (folder) folder.lastThreadId = String(args.conversationId);
      return null;
    },
    explorer_index_open: (args) => ({
      root: String(args.root),
      indexRoot: String(args.root),
      state: 'ready' as const,
      filesTotal: files.size,
      filesIndexed: files.size,
      passagesTotal: 4,
      passagesEmbedded: 4,
      passagesPerSecond: null,
      etaSeconds: null,
      message: null,
    }),
    explorer_index_rebuild: (args) => ({
      root: String(args.root),
      indexRoot: String(args.root),
      state: 'ready' as const,
      filesTotal: files.size,
      filesIndexed: files.size,
      passagesTotal: 4,
      passagesEmbedded: 4,
      passagesPerSecond: null,
      etaSeconds: null,
      message: null,
    }),
    explorer_index_close: () => null,
    explorer_locate_file: () => [],
    saved_web_article: () => null,

    explorer_read_file: (args): ExplorerFileDto => {
      const path = String(args.path);
      const entry = files.get(path);
      if (!entry) throw new Error(`File does not exist: ${path}`);
      return {
        root: String(args.root),
        path,
        text: entry.diskText,
        language: entry.language,
        sizeBytes: Buffer.byteLength(entry.diskText, 'utf8'),
        lineCount: splitLines(entry.diskText).length,
        binary: false,
        tooLarge: false,
        fingerprint: entry.fingerprint,
      };
    },
    explorer_save_file: (args): SaveOutcomeDto => {
      const path = String(args.path);
      const expectedFingerprint = String(args.expectedFingerprint);
      const text = String(args.text);
      const entry = files.get(path);
      if (!entry) throw new Error(`File does not exist: ${path}`);
      if (entry.fingerprint !== expectedFingerprint) {
        return { kind: 'conflict', text: entry.diskText, fingerprint: entry.fingerprint };
      }
      entry.diskText = text;
      entry.version += 1;
      entry.fingerprint = `fp-${path.replace(/[^a-z0-9]/gi, '-')}-${entry.version}`;
      state.staleFiles = entry.diskText !== entry.head;
      if (state.staleFiles) {
        // Mirror the Rust file watcher announcing that a watched worktree file changed on disk.
        void page
          .evaluate(
            (payload) => {
              window.__LATTICE_IPC__?.emit('git-review://changed', payload);
            },
            {
              reviewId: REVIEW_ID,
              headMoved: false,
              filesChanged: true,
              refsChanged: false,
              discussionsChanged: false,
              forgeChanged: false,
            },
          )
          .catch(() => undefined);
      }
      return { kind: 'saved', fingerprint: entry.fingerprint };
    },

    git_review_open_repository: (args) => {
      if (String(args.path) !== REPO_ROOT) throw new Error('Folder is not a git repository');
      return repository;
    },
    git_review_list_refs: () => [
      {
        name: 'refs/heads/main',
        short: 'main',
        kind: 'local',
        commit: '0'.repeat(40),
        subject: 'Initial commit',
        committedAt: now,
        aheadOfDefault: 0,
        behindDefault: 0,
      },
      {
        name: 'refs/heads/feat/review-polish',
        short: 'feat/review-polish',
        kind: 'local',
        commit: 'a'.repeat(40),
        subject: 'Polish review experience',
        committedAt: now,
        aheadOfDefault: 1,
        behindDefault: 0,
      },
    ],
    git_review_list_commits: () => [],
    git_review_list: () => (state.reviewExists ? [buildReviewSummary()] : []),
    git_review_create: (args) => {
      state.reviewExists = true;
      state.comparison = (args.comparison as ComparisonSpecDto | undefined) ?? state.comparison;
      if (typeof args.title === 'string' && args.title.trim()) state.title = args.title.trim();
      tick();
      return buildReview();
    },
    git_review_get: (args) => {
      if (!state.reviewExists || String(args.reviewId) !== REVIEW_ID) throw new Error('Review not found');
      return buildReview();
    },
    git_review_refresh: (): RefreshOutcomeDto => {
      sequence += 1;
      for (const entry of files.values()) {
        entry.head = entry.diskText;
      }
      for (const discussion of discussions) {
        discussion.anchor = { ...discussion.anchor, snapshotId: currentSnapshotId() };
      }
      state.staleFiles = false;
      tick();
      return { review: buildReview(), moved: 0, outdated: 0, fileGone: 0 };
    },
    git_review_set_comparison: (args): RefreshOutcomeDto => {
      state.comparison = (args.comparison as ComparisonSpecDto | undefined) ?? state.comparison;
      sequence += 1;
      tick();
      return { review: buildReview(), moved: 0, outdated: 0, fileGone: 0 };
    },
    git_review_rename: (args) => {
      state.title = String(args.title);
      return null;
    },
    git_review_set_state: (args) => {
      state.reviewState = args.state as GitReviewDto['state'];
      return null;
    },
    git_review_delete: () => {
      state.reviewExists = false;
      return null;
    },
    git_review_watch: (args) => {
      state.watched.push(String(args.reviewId));
      return null;
    },
    git_review_unwatch: () => null,
    git_review_presets: () => presets,
    git_review_repository_settings: () => repoSettings,
    git_review_set_repository_settings: (args) => {
      const next = args.settings as RepositorySettingsDto;
      Object.assign(repoSettings, next);
      return repoSettings;
    },
    git_review_files: (args) => filterFiles(String(args.snapshotId), args.filter as FilterDto | undefined),
    git_review_file_diff: (args): FileDiffDto => {
      const path = String(args.path);
      const entry = files.get(path);
      if (!entry) throw new Error(`No diff for ${path}`);
      return {
        path,
        base: makeSide(entry.base),
        head: makeSide(entry.head),
        diff: buildTextDiff(entry.base, entry.head),
      };
    },
    git_review_set_viewed: (args) => {
      const entry = files.get(String(args.path));
      if (!entry) throw new Error(`Unknown file: ${String(args.path)}`);
      entry.viewed = args.viewed ? 'yes' : 'no';
      return null;
    },

    git_review_discussions: (args) => {
      const path = typeof args.path === 'string' ? args.path : null;
      return path ? discussions.filter((entry) => entry.anchor.path === path) : [...discussions];
    },
    git_review_add_discussion: (args): DiscussionDto => {
      const anchor = args.anchor as AnchorDto;
      const file = files.get(anchor.path);
      const sourceText = anchor.side === 'base' ? (file?.base ?? '') : (file?.head ?? '');
      const stamp = tick();
      const discussion: DiscussionDto = {
        id: `disc-${nextDiscussionId++}`,
        anchor,
        anchorStatus: 'current',
        quoted: quoteFromText(sourceText, anchor.startLine, anchor.lineCount),
        state: 'open',
        comments: [
          {
            id: `c-${nextCommentId++}`,
            author: 'user',
            kind: args.kind as CommentDto['kind'],
            body: String(args.body),
            suggestion: typeof args.suggestion === 'string' ? args.suggestion : null,
            status: 'posted',
            conversationId: null,
            sentAt: null,
            createdAt: stamp,
            editedAt: null,
            forgeAuthor: null,
            forgeUrl: null,
            publishState: 'local',
            publishError: null,
          },
        ],
        createdAt: stamp,
        updatedAt: stamp,
        origin: 'local',
        forgeUrl: null,
      };
      discussions.push(discussion);
      return discussion;
    },
    git_review_add_comment: (args): DiscussionDto => {
      const target = discussions.find((entry) => entry.id === args.discussionId);
      if (!target) throw new Error(`Discussion not found: ${String(args.discussionId)}`);
      const stamp = tick();
      target.comments = [
        ...target.comments,
        {
          id: `c-${nextCommentId++}`,
          author: 'user',
          kind: args.kind as CommentDto['kind'],
          body: String(args.body),
          suggestion: typeof args.suggestion === 'string' ? args.suggestion : null,
          status: 'posted',
          conversationId: null,
          sentAt: null,
          createdAt: stamp,
          editedAt: null,
          forgeAuthor: null,
          forgeUrl: null,
          publishState: 'local',
          publishError: null,
        },
      ];
      target.updatedAt = stamp;
      return target;
    },
    git_review_set_discussion_state: (args): DiscussionDto => {
      const target = discussions.find((entry) => entry.id === args.discussionId);
      if (!target) throw new Error(`Discussion not found: ${String(args.discussionId)}`);
      target.state = args.state as DiscussionDto['state'];
      target.updatedAt = tick();
      return target;
    },
    git_review_edit_comment: (args): DiscussionDto => {
      const commentId = String(args.commentId);
      const target = discussions.find((entry) => entry.comments.some((comment) => comment.id === commentId));
      if (!target) throw new Error(`Comment not found: ${commentId}`);
      const stamp = tick();
      target.comments = target.comments.map((comment) =>
        comment.id === commentId
          ? {
              ...comment,
              kind: (args.kind as CommentDto['kind'] | null) ?? comment.kind,
              body: typeof args.body === 'string' ? args.body : comment.body,
              editedAt: stamp,
            }
          : comment,
      );
      target.updatedAt = stamp;
      return target;
    },
    git_review_delete_comment: (args) => {
      const commentId = String(args.commentId);
      const index = discussions.findIndex((entry) => entry.comments.some((comment) => comment.id === commentId));
      if (index >= 0) {
        discussions[index].comments = discussions[index].comments.filter((comment) => comment.id !== commentId);
        if (discussions[index].comments.length === 0) discussions.splice(index, 1);
      }
      return null;
    },
    git_review_accept_drafts: (args) => {
      const ids = new Set((args.commentIds as string[] | undefined) ?? []);
      for (const discussion of discussions) {
        discussion.comments = discussion.comments.map((comment) =>
          ids.has(comment.id) ? { ...comment, status: 'posted' as const } : comment,
        );
      }
      return null;
    },
    git_review_dismiss_drafts: () => null,

    // Code tangents & conversation bindings
    list_code_tangents: (args) => {
      const req = args.request as { root?: string; path?: string } | undefined;
      return codeTangents.filter(
        (tangent) => tangent.code?.root === req?.root && tangent.code?.path === req?.path,
      );
    },
    list_code_tangent_summaries: (args): CodeTangentSummaryDto[] => {
      const req = args.request as { root?: string } | undefined;
      const counts = new Map<string, CodeTangentSummaryDto>();
      for (const tangent of codeTangents) {
        const code = tangent.code;
        if (!code || code.root !== req?.root) continue;
        const key = `${code.path}|${code.revision ?? ''}`;
        const existing = counts.get(key);
        if (existing) existing.count += 1;
        else counts.set(key, { path: code.path, revision: code.revision, count: 1 });
      }
      return [...counts.values()];
    },
    create_code_tangent: (args): ConversationTangentDto => {
      const req = args.request as { parentConversationId: string; anchor: CodeAnchorDto };
      const id = `tangent-${nextTangentId++}`;
      const tangent: ConversationTangentDto = {
        conversationId: id,
        parentConversationId: req.parentConversationId,
        sourceConversationId: req.parentConversationId,
        sourceMessageId: null,
        selectedText: req.anchor.excerpt,
        title: `About ${req.anchor.path}:${req.anchor.startLine}`,
        createdAt: STAMP,
        updatedAt: STAMP,
        contextMessageCount: 1,
        replyCount: 0,
        code: req.anchor,
      };
      codeTangents.push(tangent);
      reviewThreads.push({
        id,
        title: tangent.title,
        spaceId: 'space_general',
        isArchived: false,
        createdAt: STAMP,
        updatedAt: STAMP,
        messageCount: 1,
        totalTokens: 0,
        modelChoice: { kind: 'default' },
        explorerRoot: req.anchor.root,
        reviewId: req.anchor.reviewId ?? null,
      });
      messagesByConversation.set(id, [
        {
          id: `msg-ctx-${id}`,
          conversationId: id,
          role: 'user',
          content: req.anchor.excerpt,
          tokens: 10,
          status: 'completed',
          createdAt: STAMP,
          metadata: null,
        },
      ]);
      return tangent;
    },

    list_conversations_explorer: () => ({ conversations: reviewThreads }),
    list_conversations: () => ({ conversations: reviewThreads }),
    get_conversation: (args) => {
      const id = (args.request as { conversationId?: string } | undefined)?.conversationId;
      const found = reviewThreads.find((item) => item.id === id) ?? reviewThreads[0];
      return { conversation: found };
    },
    create_conversation: (args) => {
      const req = args.request as { title?: string; spaceId?: string } | undefined;
      const created: Fixture<ConversationDto> = {
        id: `conv-created-${nextConversationId++}`,
        title: req?.title ?? 'Review thread',
        spaceId: req?.spaceId ?? 'space_general',
        isArchived: false,
        createdAt: STAMP,
        updatedAt: STAMP,
        messageCount: 0,
        totalTokens: 0,
        modelChoice: { kind: 'default' },
        explorerRoot: null,
        reviewId: null,
      };
      reviewThreads.unshift(created);
      return { conversation: created };
    },
    set_conversation_explorer_root: (args) => {
      const target = reviewThreads.find((item) => item.id === args.conversationId);
      if (target) target.explorerRoot = typeof args.root === 'string' ? args.root : null;
      return null;
    },
    git_review_bind_conversation: (args) => {
      const target = reviewThreads.find((item) => item.id === args.conversationId);
      if (target) target.reviewId = String(args.reviewId);
      return null;
    },
    get_conversation_messages: (args) => {
      const id = (args.request as { conversationId?: string } | undefined)?.conversationId ?? '';
      const msgs = messagesByConversation.get(id) ?? [];
      return { messages: msgs, total: msgs.length };
    },
    chat_with_conversation: (args: MockArgs) => {
      const conversationId = String(args.conversationId);
      const question = String(args.message ?? '');
      const answer = `Explanation for: ${question}`;
      const existing = messagesByConversation.get(conversationId) ?? [];
      const appended: Fixture<MessageDto>[] = [
        ...existing,
        {
          id: `msg-user-${tick()}`,
          conversationId,
          role: 'user',
          content: question,
          tokens: 12,
          status: 'completed',
          createdAt: STAMP,
          metadata: null,
        },
        {
          id: `msg-assistant-${tick()}`,
          conversationId,
          role: 'assistant',
          content: answer,
          reply: [{ type: 'text', text: answer }],
          tokens: 18,
          status: 'completed',
          createdAt: STAMP,
          metadata: null,
        },
      ];
      messagesByConversation.set(conversationId, appended);
      const tangent = codeTangents.find((entry) => entry.conversationId === conversationId);
      if (tangent) tangent.replyCount += 1;
      return {
        conversationId,
        message: answer,
        messages: appended,
        contextUsed: 1,
        sources: [],
        timingMetrics: null,
      };
    },
    list_conversation_tangents: () => [],
    list_message_bookmarks: () => ({ bookmarks: [] }),
    list_conversation_linked_documents: () => [],
    list_conversation_web_sources: () => [],
    list_passage_references: () => [],
    list_journals: () => [],
    list_loaded_models: () => [],
    list_cloud_models: () => ({ hasApiKey: false, models: [] }),
    get_batch_history: () => ({ jobs: [] }),
    list_jobs: () => [],
    list_all_documents: () => [],
    get_indexing_stats: () => ({ indexedDocuments: 0, totalChunks: 0 }),
    get_corpus_shape: () => ({ total: 0, byType: [], grownLast7Days: 0, grownToday: 0, lastIndexedAt: null }),
    generate_chat_starters: () => ({ fingerprint: '', generatedAt: STAMP, starters: [], documentCount: 0 }),
    last_learning_window_shortfall: () => null,
  }));

  return { ...shell, state } satisfies ShellBackend & { state: typeof state };
}
