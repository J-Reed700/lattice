import { act, fireEvent, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { Message } from '@/features/chat/components/Message';
import { TangentDock, TangentExpandButton } from '@/features/chat/components/tangents/TangentDock';
import { setFolderThreadHost } from '@/features/chat/model/folderThreadHost';
import { setReviewThreadHost } from '@/features/chat/model/reviewThreadHost';
import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import { useReaderStore } from '@/features/reading/stores/readerStore';
import { render } from '@/tests/renderWithQueryClient';
import { reply } from '@/tests/replyFixtures';
import type { MessageVerificationSummary, SourceWithMetadata } from '@/types/conversation';


const DEFAULT_SUMMARY: MessageVerificationSummary = {
  enabled: true,
  claimsEvaluated: 2,
  supportedClaims: 1,
  supportedClaimNotes: ['Supported statement'],
  unsupportedClaims: ['Unverified statement'],
};

let verificationSummary: MessageVerificationSummary = DEFAULT_SUMMARY;
let explorerRoot: string | null = null;
let reviewId: string | null = null;
let chipRevision: object | null = null;
const regenerateResponse = vi.fn().mockResolvedValue('answered');
const sendMessage = vi.fn().mockResolvedValue(undefined);
const retryFailedMessage = vi.fn().mockResolvedValue(undefined);
const dismissFailedMessage = vi.fn();
const deleteMessage = vi.fn().mockResolvedValue(undefined);
let latestOnDelete: (() => void | Promise<void>) | undefined;

vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (selector: (_state: unknown) => unknown) => selector({
    messageVerification: new Map([['answer', verificationSummary]]),
    messageBookmarkMap: new Map(), lastMessageSources: new Map(), messageRetrieval: new Map(),
    liveRetrieval: new Map(), liveSteps: new Map(), liveModel: new Map(), messageTurn: new Map(), inFlightGenerations: new Map(), conversations: [{ id: 'conversation', explorerRoot, reviewId }],
    regenerateResponse,
    sendMessage,
    retryFailedMessage,
    dismissFailedMessage,
    deleteMessage,
  }),
}));
vi.mock('react-router', async () => {
  const actual = await vi.importActual<typeof import('react-router')>('react-router');
  return { ...actual, useNavigate: () => vi.fn() };
});
vi.mock('@/shared/settings/useSettingsQuery', () => ({
  useSettingsQuery: () => ({ data: undefined }),
  useUpdateSettingsMutation: () => ({ mutateAsync: vi.fn() }),
}));
vi.mock('@/features/reading/hooks/usePassageReferencesQuery', () => ({ usePassageReferenceIds: () => [] }));
vi.mock('@/features/model/hooks/useActiveModels', () => ({ useActiveModels: () => ({ activeModels: null }) }));
vi.mock('@/features/model/hooks/useDownloadedModels', () => ({ useDownloadedModels: () => ({ downloadedModels: [] }) }));
vi.mock('@/features/model/hooks/useLoadedModels', () => ({ useLoadedModels: () => [], degradedReasonFor: () => null }));
// The chips the answer body draws are what the reader is opened from, so the
// viewer stands in for tiptap by drawing them.
vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: ({ content, marks, citationNumbers, claims, claimsActivatable, showEvidence = true, codeRefs }: { content?: string; marks?: number[]; citationNumbers?: number[]; claims?: { sentence: string }[]; claimsActivatable?: boolean; showEvidence?: boolean; codeRefs?: boolean }) => (
    <div data-content={content} data-marks={JSON.stringify(marks ?? [])}>
      Answer body
      {codeRefs && (
        <span
          data-code-ref="src/example.ts"
          data-code-ref-start="12"
          data-code-ref-end="14"
          data-code-ref-revision={chipRevision ? JSON.stringify(chipRevision) : undefined}
        >
          src/example.ts:12-14
        </span>
      )}
      {/* Each source is cited twice, as a long answer cites it: two marks, two sentences. */}
      {showEvidence && (citationNumbers ?? []).flatMap((number) =>
        [0, 1].map((at) => (
          <span key={`${number}-${at}`} className="cite-chip" data-cite={number} data-cite-at={at}>{number}</span>
        ))
      )}
      {showEvidence && (claims ?? []).map((claim, index) => (
        // Marked, not repeated: the real viewer decorates text already in the answer.
        <span key={claim.sentence} className="claim" data-claim={index} tabIndex={claimsActivatable ? 0 : undefined}>checked sentence</span>
      ))}
    </div>
  ),
}));
// What the popover offers is its own file's business; here, only that it opens.
vi.mock('@/features/chat/components/actions/ClaimActionsPopover', () => ({
  ClaimActionsPopover: ({ verdict }: { verdict: { sentence: string } }) => (
    <div role="dialog" aria-label="Claim actions">{verdict.sentence}</div>
  ),
}));
vi.mock('@/features/chat/components/MessageActions', () => ({
  MessageActions: ({ onDelete }: { onDelete?: () => void | Promise<void> }) => {
    latestOnDelete = onDelete;
    return null;
  },
}));
vi.mock('@/features/chat/components/turn/TurnRecord', () => ({ TurnRecord: () => null }));
// Owned by another track; this file is about what the answer itself does.
vi.mock('@/features/chat/components/EvidenceMargin', () => ({ EvidenceMargin: () => null }));
vi.mock('@/features/reading/components/SourceCitations', () => ({ SourceCitations: () => null }));

const source = (number: number): SourceWithMetadata => ({
  documentId: `document-${number}`,
  chunkId: `chunk-${number}`,
  fileName: `Source ${number}.md`,
  filePath: `/vault/source-${number}.md`,
  mimeType: 'text/markdown',
  category: 'note',
  content: `Passage ${number}`,
  score: 0.5,
  fileSizeBytes: 1024,
  modifiedAt: '2026-09-19T00:00:00.000Z',
  citationId: number,
});

function renderAnswer(sources?: SourceWithMetadata[]) {
  render(<Message message={{ id: 'answer', role: 'assistant', content: 'Answer', createdAt: new Date().toISOString(), conversationId: 'conversation', ...(sources ? { sources } : {}) } as Parameters<typeof Message>[0]['message']} />);
}

beforeEach(() => {
  verificationSummary = DEFAULT_SUMMARY;
  explorerRoot = null;
  reviewId = null;
  chipRevision = null;
  deleteMessage.mockClear();
  latestOnDelete = undefined;
  useReaderStore.setState({ session: null, resolvedLocations: new Map() });
  useCitationDisplayStore.setState({ visible: true });
});

describe('clean reading', () => {
  it('keeps Explorer file navigation working when citations are hidden', () => {
    explorerRoot = '/project';
    const reveal = vi.fn();
    setFolderThreadHost({ focusFor: () => null, reveal, openFile: vi.fn() });
    try {
      useCitationDisplayStore.setState({ visible: false });
      renderAnswer();
      fireEvent.click(screen.getByText('src/example.ts:12-14'));
      expect(reveal).toHaveBeenCalledWith('src/example.ts', { startLine: 12, endLine: 14 });
    } finally {
      setFolderThreadHost(null);
    }
  });

  it('hides citation marks, verification highlights and evidence controls without changing the answer', () => {
    verificationSummary = {
      ...DEFAULT_SUMMARY,
      claimVerdicts: [
        { sentence: 'A checked sentence.', citationIds: [1], verdict: 'supported', method: 'judge' },
      ],
    };
    renderAnswer([source(1)]);
    expect(document.querySelector('[data-cite="1"]')).not.toBeNull();
    expect(document.querySelector('[data-claim="0"]')).not.toBeNull();
    expect(screen.getByRole('button', { name: /Partially verified/ })).toBeVisible();

    act(() => useCitationDisplayStore.getState().setVisible(false));

    expect(screen.getByText('Answer body')).toBeVisible();
    expect(document.querySelector('[data-cite]')).toBeNull();
    expect(document.querySelector('[data-claim]')).toBeNull();
    expect(screen.queryByRole('button', { name: /Partially verified/ })).not.toBeInTheDocument();
    expect(screen.queryByText('Sources')).not.toBeInTheDocument();
  });
});

describe('a review thread\'s references', () => {
  const host = () => ({ focusFor: vi.fn(() => null), reveal: vi.fn(), revealOnDisk: vi.fn() });

  it('open in the review, not in the folder, though the thread is bound to the folder too', () => {
    explorerRoot = '/project';
    reviewId = 'r1';
    const folder = vi.fn();
    const review = host();
    setFolderThreadHost({ focusFor: () => null, reveal: folder, openFile: vi.fn() });
    setReviewThreadHost(review);
    try {
      renderAnswer();
      fireEvent.click(screen.getByText('src/example.ts:12-14'));
      expect(review.revealOnDisk).toHaveBeenCalledWith('src/example.ts', { first: 12, last: 14 });
      expect(folder).not.toHaveBeenCalled();
    } finally {
      setFolderThreadHost(null);
      setReviewThreadHost(null);
    }
  });

  it('name a version of the file when the reference does: a side of a round', () => {
    explorerRoot = '/project';
    reviewId = 'r1';
    chipRevision = { at: 'inSnapshot', snapshotId: 's1', side: 'base', path: 'src/example.ts' };
    const review = host();
    setReviewThreadHost(review);
    try {
      renderAnswer();
      fireEvent.click(screen.getByText('src/example.ts:12-14'));
      expect(review.reveal).toHaveBeenCalledWith(chipRevision, { first: 12, last: 14 });
      expect(review.revealOnDisk).not.toHaveBeenCalled();
    } finally {
      setReviewThreadHost(null);
    }
  });

  it('opens code-tangent file references in the review when the open review hosts that repository', () => {
    explorerRoot = '/project';
    reviewId = null;
    const folder = vi.fn();
    const review = { ...host(), root: '/project' };
    setFolderThreadHost({ focusFor: () => null, reveal: folder, openFile: vi.fn() });
    setReviewThreadHost(review);
    try {
      renderAnswer();
      fireEvent.click(screen.getByText('src/example.ts:12-14'));
      expect(review.revealOnDisk).toHaveBeenCalledWith('src/example.ts', { first: 12, last: 14 });
      expect(folder).not.toHaveBeenCalled();
    } finally {
      setFolderThreadHost(null);
      setReviewThreadHost(null);
    }
  });

  it('are opened as files in a folder thread, which has no versions', () => {
    explorerRoot = '/project';
    chipRevision = { at: 'atCommit', commit: 'd4e5f6a', path: 'src/example.ts' };
    const folder = vi.fn();
    const review = host();
    setFolderThreadHost({ focusFor: () => null, reveal: folder, openFile: vi.fn() });
    setReviewThreadHost(review);
    try {
      renderAnswer();
      fireEvent.click(screen.getByText('src/example.ts:12-14'));
      expect(folder).toHaveBeenCalledWith('src/example.ts', { startLine: 12, endLine: 14 });
      expect(review.reveal).not.toHaveBeenCalled();
    } finally {
      setFolderThreadHost(null);
      setReviewThreadHost(null);
    }
  });

  it.each([['Explorer', null], ['Review', 'r1']])('leave an expanded tangent as wide as the reader made it, in %s', (_surface, openReview) => {
    explorerRoot = '/project';
    reviewId = openReview;
    const folder = vi.fn();
    const review = host();
    setFolderThreadHost({ focusFor: () => null, reveal: folder, openFile: vi.fn() });
    setReviewThreadHost(review);
    try {
      render(
        <TooltipProvider>
          <TangentDock id="tangents" label="Tangents" onClose={vi.fn()}>
            <TangentExpandButton />
            <Message message={{ id: 'answer', role: 'assistant', content: 'Answer', createdAt: new Date().toISOString(), conversationId: 'conversation' } as Parameters<typeof Message>[0]['message']} />
          </TangentDock>
        </TooltipProvider>,
      );
      fireEvent.click(screen.getByRole('button', { name: 'Expand tangents' }));
      fireEvent.click(screen.getByText('src/example.ts:12-14'));

      expect(openReview ? review.revealOnDisk : folder).toHaveBeenCalledTimes(1);
      expect(screen.getByRole('complementary', { name: 'Tangents' })).toHaveAttribute('data-expanded');
    } finally {
      setFolderThreadHost(null);
      setReviewThreadHost(null);
    }
  });

  it('are drawn for a review thread with no folder of its own', () => {
    reviewId = 'r1';
    renderAnswer();
    expect(screen.getByText('src/example.ts:12-14')).toBeInTheDocument();
  });

  it('are not drawn for a thread bound to nothing', () => {
    renderAnswer();
    expect(screen.queryByText('src/example.ts:12-14')).not.toBeInTheDocument();
  });
});

describe('message verification disclosure', () => {
  it('opens details above the answer on click and closes on a second click', () => {
    renderAnswer();
    const badge = screen.getByRole('button', { name: /Partially verified/ });
    fireEvent.click(badge);
    expect(screen.getByRole('region', { name: 'Verification details' })).toBeVisible();
    expect(screen.getByText('Unverified statement')).toBeVisible();
    expect(badge).toHaveAttribute('aria-expanded', 'true');
    fireEvent.click(badge);
    expect(screen.queryByRole('region', { name: 'Verification details' })).not.toBeInTheDocument();
  });

  it('reports a contradiction as worse than an ungrounded claim', () => {
    // The backend lists contradictions inside `unsupportedClaims` too, so the
    // badge must not report the stronger finding as the milder one.
    verificationSummary = {
      enabled: true,
      claimsEvaluated: 3,
      supportedClaims: 1,
      supportedClaimNotes: ['Supported statement'],
      unsupportedClaims: ['Refuted statement', 'Unverified statement'],
      contradictedClaims: ['Refuted statement'],
      verdictCounts: { supported: 1, contradicted: 1, unsupported: 1, unverified: 0 },
      claimVerdicts: [
        {
          sentence: 'Refuted statement',
          citationIds: [1],
          verdict: 'contradicted',
          evidenceQuote: 'The report states the opposite.',
          method: 'judge',
        },
      ],
      judgeUsed: true,
    };
    renderAnswer();

    const badge = screen.getByRole('button', { name: /Contradicted · 1/ });
    expect(screen.queryByRole('button', { name: /Partially verified/ })).not.toBeInTheDocument();

    fireEvent.click(badge);
    expect(screen.getByText('Contradicted by your sources')).toBeVisible();
    // The evidence the judge read, so the verdict can be checked rather than
    // taken on faith.
    expect(screen.getByText(/The report states the opposite\./)).toBeVisible();
    // The contradicted claim is not repeated in the unverified column.
    expect(screen.getByText('Unverified statement')).toBeVisible();
    expect(screen.getAllByText('Refuted statement')).toHaveLength(1);
  });

  it('says the answer is being checked while its check runs', () => {
    verificationSummary = { enabled: true, pending: true };
    renderAnswer();
    const badge = screen.getByRole('button', { name: /Checking…/ });
    expect(badge).not.toHaveAttribute('aria-expanded');
    fireEvent.click(badge);
    expect(screen.queryByRole('region', { name: 'Verification details' })).not.toBeInTheDocument();
  });

  it('keeps unchecked claims apart from ungrounded ones', () => {
    verificationSummary = {
      enabled: true,
      claimsEvaluated: 3,
      supportedClaims: 2,
      supportedClaimNotes: ['Supported statement', 'Another supported statement'],
      unsupportedClaims: [],
      contradictedClaims: [],
      verdictCounts: { supported: 2, contradicted: 0, unsupported: 0, unverified: 1 },
      claimVerdicts: [
        {
          sentence: 'Yields rose by 42 percent.',
          citationIds: [1],
          verdict: 'unverified',
          method: 'lexical',
          unverifiedReason: 'judge_failed',
        },
      ],
      judgeUsed: true,
    };
    renderAnswer();

    const badge = screen.getByRole('button', { name: /Partly checked · 1 not checked/ });
    expect(screen.queryByRole('button', { name: /Partially verified/ })).not.toBeInTheDocument();
    fireEvent.click(badge);
    expect(screen.getByText('Not checked')).toBeVisible();
    expect(screen.queryByText('Not found in your sources')).not.toBeInTheDocument();
    expect(
      screen.getByText('Every checked claim is grounded in your sources · 2 of 3 claims checked')
    ).toBeVisible();
  });

  it('keeps the old badge for messages verified before the judge existed', () => {
    // No `contradictedClaims` at all is "not judged", never "nothing was
    // contradicted".
    renderAnswer();
    expect(screen.getByRole('button', { name: /Partially verified · 1/ })).toBeInTheDocument();
  });

  it('shows General knowledge badge and tooltip in hybrid mode with no evaluated claims', () => {
    verificationSummary = {
      enabled: true,
      claimsEvaluated: 0,
      groundingMode: 'hybrid',
    };
    renderAnswer();

    const badge = screen.getByRole('button', { name: /General knowledge/ });
    expect(badge).toHaveAttribute(
      'title',
      'Answered from general knowledge without source citations. Turn on Sources only for document-only answers.'
    );
    expect(badge).not.toHaveAttribute('aria-expanded');
    expect(badge.querySelector('svg')).toHaveAttribute('aria-hidden', 'true');
  });

  it('shows an interrupted tooltip on Not checked badges', () => {
    verificationSummary = {
      enabled: true,
      interrupted: true,
    };
    renderAnswer();

    const badge = screen.getByRole('button', { name: /Not checked/ });
    expect(badge).toHaveAttribute('title', 'Verification was interrupted before finishing.');
  });

  it('shows Sources verified badge, tooltip, and hybrid summary line when cited claims pass', () => {
    verificationSummary = {
      enabled: true,
      claimsEvaluated: 2,
      supportedClaims: 2,
      supportedClaimNotes: ['Claim one', 'Claim two'],
      unsupportedClaims: [],
      contradictedClaims: [],
      verdictCounts: { supported: 2, contradicted: 0, unsupported: 0, unverified: 0 },
      groundingMode: 'hybrid',
      citedOnly: true,
    };
    renderAnswer();

    const badge = screen.getByRole('button', { name: /Sources verified/ });
    expect(badge).toHaveAttribute(
      'title',
      'Cited claims verified against your sources; uncited parts may use general knowledge.'
    );

    fireEvent.click(badge);
    expect(
      screen.getByText('All cited claims are grounded in your sources · 2 claims checked · uncited parts may use general knowledge')
    ).toBeVisible();
  });

  it('keeps Verified and Nothing to verify when groundingMode is strict or undefined', () => {
    verificationSummary = {
      enabled: true,
      claimsEvaluated: 0,
      groundingMode: 'strict',
    };
    const first = render(<Message message={{ id: 'answer', role: 'assistant', content: 'Answer', createdAt: new Date().toISOString(), conversationId: 'conversation' } as Parameters<typeof Message>[0]['message']} />);
    expect(screen.getByRole('button', { name: /Nothing to verify/ })).toBeInTheDocument();
    first.unmount();

    verificationSummary = {
      enabled: true,
      claimsEvaluated: 2,
      supportedClaims: 2,
      unsupportedClaims: [],
      verdictCounts: { supported: 2, contradicted: 0, unsupported: 0, unverified: 0 },
    };
    renderAnswer();
    expect(screen.getByRole('button', { name: /^Verified$/ })).toBeInTheDocument();
  });
});

describe('a checked sentence of the answer', () => {
  const summaryWithVerdict: MessageVerificationSummary = {
    ...DEFAULT_SUMMARY,
    claimVerdicts: [
      { sentence: 'Canopy cools streets by 1.2 °C.', citationIds: [1], verdict: 'unsupported', method: 'judge' },
    ],
  };

  it('offers its actions when it is clicked', () => {
    verificationSummary = summaryWithVerdict;
    renderAnswer([source(1)]);

    fireEvent.click(document.querySelector('[data-claim="0"]')!);

    expect(screen.getByRole('dialog', { name: 'Claim actions' })).toHaveTextContent('Canopy cools streets');
    // A sentence is not a citation: the reader stays shut.
    expect(useReaderStore.getState().session).toBeNull();
  });

  it('activates claim actions and inline code refs from the keyboard via Enter and Space', () => {
    verificationSummary = summaryWithVerdict;
    explorerRoot = '/project';
    const reveal = vi.fn();
    setFolderThreadHost({ focusFor: () => null, reveal, openFile: vi.fn() });
    try {
      renderAnswer([source(1)]);

      // The keyboard reaches a sentence only where the viewer was asked to make it a button.
      expect(document.querySelector('[data-claim="0"]')).toHaveAttribute('tabindex', '0');
      fireEvent.keyDown(document.querySelector('[data-claim="0"]')!, { key: 'Enter' });
      expect(screen.getByRole('dialog', { name: 'Claim actions' })).toHaveTextContent('Canopy cools streets');

      fireEvent.keyDown(screen.getByText('src/example.ts:12-14'), { key: ' ' });
      expect(reveal).toHaveBeenCalledWith('src/example.ts', { startLine: 12, endLine: 14 });
    } finally {
      setFolderThreadHost(null);
    }
  });

  it('is not drawn when verification was off for the turn', () => {
    verificationSummary = { ...summaryWithVerdict, enabled: false };
    renderAnswer([source(1)]);

    expect(document.querySelector('[data-claim]')).toBeNull();
  });
});

describe('opening the source reader from an answer', () => {
  it('hands the reader every citation on the answer, opened at the chip that was clicked', () => {
    renderAnswer([source(1), source(2)]);

    fireEvent.click(document.querySelector('[data-cite="2"]')!);

    const session = useReaderStore.getState().session;
    expect(session?.ownerKey).toBe('answer');
    expect(session?.index).toBe(1);
    // All of them, so `[` / `]` can travel the whole answer from here.
    expect(session?.citations.map((citation) => citation.chunkId)).toEqual(['chunk-1', 'chunk-2']);
  });

  it('lights the citation the reader is showing, and only in the answer it came from', () => {
    renderAnswer([source(1), source(2)]);
    const chip = () => document.querySelector('[data-cite="2"]')!;

    act(() => {
      useReaderStore.getState().open('another-answer', [source(2)], 0);
    });
    // Same number, different answer: that is a different passage.
    expect(chip().classList.contains('is-lit')).toBe(false);

    act(() => {
      useReaderStore.getState().open('answer', [source(1), source(2)], 1);
    });
    expect(chip().classList.contains('is-lit')).toBe(true);

    act(() => {
      useReaderStore.getState().close();
    });
    expect(chip().classList.contains('is-lit')).toBe(false);
  });

  it('tells the reader which mark of a source was clicked, and lights that mark alone', () => {
    renderAnswer([source(1), source(2)]);
    const marks = () => Array.from(document.querySelectorAll('[data-cite="2"]'));

    fireEvent.click(marks()[1]!);

    // The same source further down the answer stands for a different sentence.
    expect(useReaderStore.getState().session?.occurrence).toBe(1);
    expect(marks().map((mark) => mark.classList.contains('is-lit'))).toEqual([false, true]);

    fireEvent.click(marks()[0]!);

    expect(useReaderStore.getState().session?.occurrence).toBe(0);
    expect(marks().map((mark) => mark.classList.contains('is-lit'))).toEqual([true, false]);
  });
});

describe('drawing a reply', () => {
  const pieces = reply('Kale bolts in heat ', 3, '. Chard does not.');
  const body = () => document.querySelector<HTMLElement>('[data-content]')!;
  const drawn = () => ({ content: body().dataset.content, marks: body().dataset.marks });

  it('draws a loaded message and a streamed one alike from the same pieces', () => {
    const base = { role: 'assistant', content: 'Kale bolts in heat [s3]. Chard does not.', reply: pieces, createdAt: new Date().toISOString(), conversationId: 'conversation' };
    const loaded = render(<Message message={{ ...base, id: 'answer', status: 'completed' } as Parameters<typeof Message>[0]['message']} />);
    const fromLoaded = drawn();
    loaded.unmount();
    render(<Message message={{ ...base, tempId: 'streaming', status: 'pending' } as Parameters<typeof Message>[0]['message']} />);

    expect(drawn()).toEqual(fromLoaded);
    expect(fromLoaded.marks).toBe('[3]');
  });

  it('draws bracketed text that is not a reference as the text it is', () => {
    render(<Message message={{ id: 'answer', role: 'assistant', content: 'Step [3] is ordinary text.', status: 'completed', createdAt: new Date().toISOString(), conversationId: 'conversation' } as Parameters<typeof Message>[0]['message']} />);

    expect(body().dataset.content).toBe('Step [3] is ordinary text.');
    expect(body().dataset.marks).toBe('[]');
  });
});

describe('a question that failed to send', () => {
  const question = (isLastTurn: boolean) =>
    render(
      <Message
        isLastTurn={isLastTurn}
        message={{ id: 'question', role: 'user', content: 'Why radishes?', status: 'failed', createdAt: new Date().toISOString(), conversationId: 'conversation' } as Parameters<typeof Message>[0]['message']}
      />
    );

  it('offers to ask it again', () => {
    regenerateResponse.mockClear();
    question(true);

    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));

    expect(regenerateResponse).toHaveBeenCalledWith('conversation');
  });

  it('resends the unsaved text with its original attachments and tool preferences', () => {
    const retryContext = {
      toolPreferences: { knowledgeBase: false, webSearch: true, turnMode: 'query' as const },
      attachmentNames: ['Manual.pdf'],
      attachmentDocumentIds: ['doc-manual'],
    };
    retryFailedMessage.mockClear();
    regenerateResponse.mockClear();
    render(<Message message={{
      tempId: 'failed-temp', conversationId: 'conversation', role: 'user',
      content: 'Search this manual', status: 'failed', createdAt: new Date().toISOString(),
      retryContext,
    }} />);

    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));

    expect(retryFailedMessage).toHaveBeenCalledWith('failed-temp');
    expect(regenerateResponse).not.toHaveBeenCalled();
  });

  it('does not offer it further up the thread, where asking again would re-ask a different question', () => {
    question(false);

    expect(screen.getByText("Message didn't send")).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Try again' })).toBeNull();
  });

  it('shows the specific error message from message.error or metadata.error instead of a generic fallback', () => {
    render(
      <Message
        isLastTurn
        message={{
          id: 'q-err-1',
          role: 'user',
          content: 'Why?',
          status: 'failed',
          error: 'Model quota exceeded',
          createdAt: new Date().toISOString(),
          conversationId: 'conversation',
        } as Parameters<typeof Message>[0]['message']}
      />
    );
    expect(screen.getByText('Model quota exceeded')).toBeInTheDocument();
    expect(screen.queryByText("Message didn't send")).not.toBeInTheDocument();

    render(
      <Message
        isLastTurn={false}
        message={{
          id: 'q-err-2',
          role: 'user',
          content: 'Why again?',
          status: 'failed',
          metadata: JSON.stringify({ error: 'Context window overflow' }),
          createdAt: new Date().toISOString(),
          conversationId: 'conversation',
        } as Parameters<typeof Message>[0]['message']}
      />
    );
    expect(screen.getByText('Context window overflow')).toBeInTheDocument();
  });

  it('shows Stopped and Try again (without "Message didn\'t send") on a stopped unanswered question', () => {
    regenerateResponse.mockClear();
    render(
      <Message
        isLastTurn
        message={{
          id: 'q-stopped',
          role: 'user',
          content: 'Why was I stopped?',
          status: 'failed',
          metadata: JSON.stringify({ requestId: 'req-stop', cancelled: true }),
          createdAt: new Date().toISOString(),
          conversationId: 'conversation',
        } as Parameters<typeof Message>[0]['message']}
      />
    );

    expect(screen.getByText('Stopped')).toBeInTheDocument();
    expect(screen.queryByText("Message didn't send")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(regenerateResponse).toHaveBeenCalledWith('conversation');
  });

  it('shows Stopped on a partial assistant reply saved on Stop', () => {
    render(
      <Message
        isLastTurn
        message={{
          id: 'a-stopped',
          role: 'assistant',
          content: 'Entropy measures ',
          status: 'completed',
          metadata: JSON.stringify({ cancelled: true }),
          createdAt: new Date().toISOString(),
          conversationId: 'conversation',
        } as Parameters<typeof Message>[0]['message']}
      />
    );

    expect(screen.getByText('Stopped')).toBeInTheDocument();
  });
});

describe('the files a message brought in', () => {
  const userMessage = (metadata?: string) =>
    ({
      id: 'user-1',
      role: 'user',
      content: 'What does this say?',
      createdAt: new Date().toISOString(),
      conversationId: 'conversation',
      ...(metadata ? { metadata } : {}),
    }) as Parameters<typeof Message>[0]['message'];

  it('shows the attachment names stamped on the message when it was sent', () => {
    render(
      <Message
        message={userMessage(JSON.stringify({ attachments: ['Transect.md', 'notes.txt'] }))}
      />
    );

    expect(screen.getByText('Transect.md')).toBeInTheDocument();
    expect(screen.getByText('notes.txt')).toBeInTheDocument();
  });

  it('shows nothing when there is no record, and survives a broken one', () => {
    const { unmount } = render(<Message message={userMessage()} />);
    expect(screen.queryByText('Transect.md')).not.toBeInTheDocument();
    unmount();

    render(<Message message={userMessage('not json')} />);
    expect(screen.queryByText('Transect.md')).not.toBeInTheDocument();
  });
});

describe('deleting a message', () => {
  it('asks in a themed dialog and deletes only after confirmation', async () => {
    const nativeConfirm = vi.spyOn(window, 'confirm');
    try {
      renderAnswer();
      expect(latestOnDelete).toBeTypeOf('function');

      act(() => { void latestOnDelete?.(); });
      expect(nativeConfirm).not.toHaveBeenCalled();
      expect(deleteMessage).not.toHaveBeenCalled();

      const dialog = screen.getByRole('dialog');
      expect(within(dialog).getByText('Delete message?')).toBeInTheDocument();

      fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
      expect(deleteMessage).not.toHaveBeenCalled();

      act(() => { void latestOnDelete?.(); });
      await act(async () => {
        fireEvent.click(within(screen.getByRole('dialog')).getByRole('button', { name: /^Delete/ }));
      });
      expect(deleteMessage).toHaveBeenCalledWith('conversation', 'answer');
    } finally {
      nativeConfirm.mockRestore();
    }
  });
});
