import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { ApiProvider } from '@/contexts/ApiContext';
import { EntryEditor } from '@/features/journal/components/EntryEditor';
import { useReaderStore } from '@/features/reading/stores/readerStore';
import { createTestApi } from '@/tests/apiClient';

vi.mock('@/components/TiptapEditor', () => ({
  TiptapEditor: ({
    onCitationClick,
    onCitationHover,
    onCitationLeave,
    onWikilinkClick,
    ariaLabel,
  }: {
    onCitationClick?: (number: number, occurrence: number) => void;
    onCitationHover?: (number: number, occurrence: number, rect: DOMRect) => void;
    onCitationLeave?: () => void;
    onWikilinkClick?: (title: string) => void;
    ariaLabel?: string;
  }) => (
    <>
      <div role="textbox" aria-label={ariaLabel} />
      <button type="button" onClick={() => onWikilinkClick?.('Bread')}>Wikilink</button>
      <button
        type="button"
        onClick={() => onCitationClick?.(2, 0)}
        onMouseEnter={(e) => onCitationHover?.(2, 0, e.currentTarget.getBoundingClientRect())}
        onMouseLeave={() => onCitationLeave?.()}
      >
        Inline citation [2]
      </button>
      <button
        type="button"
        onClick={() => onCitationClick?.(2, 1)}
        onMouseEnter={(e) => onCitationHover?.(2, 1, e.currentTarget.getBoundingClientRect())}
        onMouseLeave={() => onCitationLeave?.()}
      >
        Second inline citation [2]
      </button>
    </>
  ),
}));
vi.mock('@/features/journal/components/EntryHeader', () => ({
  EntryHeader: ({ actions }: { actions?: React.ReactNode }) => (
    <div>
      Page header
      {actions}
    </div>
  ),
}));
vi.mock('@/features/journal/components/EntryFromConversation', () => ({ EntryFromConversation: () => <div>Conversation panel</div> }));
vi.mock('@/features/journal/components/EntryHighlightsStrip', () => ({
  EntryHighlightsStrip: () => <div>Highlights panel</div>,
}));
vi.mock('@/features/journal/components/EntryActionRail', () => ({ EntryActionRail: () => <div>Actions</div> }));
vi.mock('@/features/reading/components/FilePreviewModal', () => ({
  FilePreviewModal: (props: {
    source: { documentId: string; chunkId: string; pageNumber?: number; content: string; citationId?: number; anchoredBy?: Array<{ relation: string; anchors: Array<{ exact: string }> }> };
    citationContent?: string;
    occurrence?: number | null;
  }) => (
    <div
      data-testid="source-reader"
      data-document={props.source?.documentId}
      data-chunk={props.source?.chunkId}
      data-page={props.source?.pageNumber}
      data-citation-id={props.source?.citationId ?? ''}
      data-relation={props.source?.anchoredBy?.[0]?.relation ?? ''}
      data-anchor-exact={props.source?.anchoredBy?.[0]?.anchors?.[0]?.exact ?? ''}
      data-occurrence={props.occurrence ?? ''}
      data-content={props.citationContent}
      data-passage={props.source?.content}
    />
  ),
}));

const source = {
  documentId: 'doc-1', chunkId: 'chunk-main', fileName: 'Study.pdf', filePath: '/Study.pdf',
  mimeType: 'application/pdf', category: 'PDF Document', content: 'Main excerpt', score: 0.9,
  fileSizeBytes: 10, modifiedAt: '2026-09-01T00:00:00Z', citationId: 2,
  path: null, position: null,
  chunkExcerpts: [
    { chunkId: 'chunk-main', excerpt: 'Main excerpt', score: 0.9, pageNumber: 2 },
    { chunkId: 'chunk-secondary', excerpt: 'Secondary exact passage', score: 0.8, pageNumber: 7 },
  ],
};

function defaultCitations(sources: typeof source[]) {
  return sources.map((item) => ({
    number: item.citationId ?? 1,
    support: {
      relation: 'cites' as const,
      anchors: [{ exact: item.content, span: null }],
    },
  }));
}

function renderEditor(
  sources = [source],
  overridesOrCitations:
    | Partial<React.ComponentProps<typeof EntryEditor>>
    | NonNullable<React.ComponentProps<typeof EntryEditor>['activeNote']>['citations'] = {},
  citations = Array.isArray(overridesOrCitations) ? overridesOrCitations : defaultCitations(sources),
  api = createTestApi({}),
) {
  const overrides = Array.isArray(overridesOrCitations) ? {} : overridesOrCitations;
  return render(
    <ApiProvider client={api}><MemoryRouter>
      <TooltipProvider>
        <EntryEditor
          activeNote={{
            id: 'page-1', revision: 0, title: 'Research', journalId: 'journal-1',
            content: 'The result is clear [2]. A second claim [2].',
            linkedDocumentIds: [], linkedConversationIds: [], highlights: [], stickyNotes: [],
            conversationSnapshots: [], sources, citations, createdAt: '', updatedAt: '',
          }}
          isLoadingNote={false} loadError={null} saveError={null} hasPendingChanges={false} isSaving={false}
          onSaveNow={vi.fn()} onUpdateNoteContent={vi.fn()} onAddHighlight={vi.fn()} onRemoveHighlight={vi.fn()}
          pinnedHighlightIds={new Set()} onTogglePinnedHighlight={vi.fn()} journalName="Journal" pageTitle="Research"
          isDefaultPage={false} onRenamePage={vi.fn()} onOpenPage={vi.fn()} selectedEntry={null} selectedEntryMessages={[]}
          selectedEntryLoading={false} pinnedEntryCount={0} deckCount={0} crossEntrySources={[]}
          crossEntryLoading={false} scannedConversationCount={0} onJumpToEntry={vi.fn()}
          onSynthesize={vi.fn(async () => true)} onNotify={vi.fn()}
          {...overrides}
        />
      </TooltipProvider>
    </MemoryRouter></ApiProvider>,
  );
}

describe('EntryEditor source citations', () => {
  beforeEach(() => {
    useReaderStore.setState({ session: null });
    localStorage.clear();
  });

  it('defaults the context rail closed and toggles it open from the header', () => {
    renderEditor();
    expect(screen.queryByRole('tab', { name: /Sources/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Show conversation and highlights' }));
    expect(screen.getByRole('tab', { name: /Sources/ })).toBeInTheDocument();
  });

  it('keeps the rail collapsed on initial mount even with a selected entry, and opens it on explicit pick', () => {
    const picked = { id: 'entry-1', title: 'Canopy notes', updatedAt: '2026-10-18T00:00:00Z', messageCount: 2 };
    const { rerender } = renderEditor([source], { selectedEntry: picked, openContextRequest: 0 });
    expect(screen.queryByRole('tab', { name: /Conversation/ })).not.toBeInTheDocument();

    rerender(
      <ApiProvider client={createTestApi({})}><MemoryRouter>
        <TooltipProvider>
          <EntryEditor
            activeNote={{
              id: 'page-1', revision: 0, title: 'Research', journalId: 'journal-1',
              content: 'The result is clear [2]. A second claim [2].',
              linkedDocumentIds: [], linkedConversationIds: [], highlights: [], stickyNotes: [],
              conversationSnapshots: [], sources: [source], citations: defaultCitations([source]), createdAt: '', updatedAt: '',
            }}
            isLoadingNote={false} loadError={null} saveError={null} hasPendingChanges={false} isSaving={false}
            onSaveNow={vi.fn()} onUpdateNoteContent={vi.fn()} onAddHighlight={vi.fn()} onRemoveHighlight={vi.fn()}
            pinnedHighlightIds={new Set()} onTogglePinnedHighlight={vi.fn()} journalName="Journal" pageTitle="Research"
            isDefaultPage={false} onRenamePage={vi.fn()} onOpenPage={vi.fn()} selectedEntry={picked} selectedEntryMessages={[]}
            selectedEntryLoading={false} pinnedEntryCount={0} deckCount={0} crossEntrySources={[]}
            crossEntryLoading={false} scannedConversationCount={0} onJumpToEntry={vi.fn()}
            onSynthesize={vi.fn(async () => true)} onNotify={vi.fn()} openContextRequest={1}
          />
        </TooltipProvider>
      </MemoryRouter></ApiProvider>,
    );
    expect(screen.getByRole('tab', { name: /Conversation/ })).toBeInTheDocument();
  });

  it('opens a wikilinked page of the same journal every time it is clicked', async () => {
    const onOpenPage = vi.fn();
    const listWorkspaceNotes = vi.fn().mockResolvedValue({ ok: true, data: { notes: [{ id: 'page-2', title: 'Bread', journalId: 'journal-1' }] } });
    renderEditor([source], { onOpenPage }, undefined, createTestApi({ listWorkspaceNotes }));
    const link = screen.getByRole('button', { name: 'Wikilink' });
    fireEvent.click(link);
    await waitFor(() => expect(onOpenPage).toHaveBeenCalledTimes(1));
    fireEvent.click(link);
    await waitFor(() => expect(onOpenPage).toHaveBeenCalledTimes(2));
    expect(onOpenPage).toHaveBeenLastCalledWith('page-2');
  });

  it('prefers this journal’s page when another journal has one of the same name', async () => {
    const onOpenPage = vi.fn();
    const listWorkspaceNotes = vi.fn().mockResolvedValue({ ok: true, data: { notes: [
      { id: 'elsewhere', title: 'Bread', journalId: 'journal-9' },
      { id: 'page-2', title: 'Bread', journalId: 'journal-1' },
    ] } });
    renderEditor([source], { onOpenPage }, undefined, createTestApi({ listWorkspaceNotes }));
    fireEvent.click(screen.getByRole('button', { name: 'Wikilink' }));
    await waitFor(() => expect(onOpenPage).toHaveBeenCalledWith('page-2'));
  });

  it('follows only the wikilink clicked last when an earlier lookup is slower', async () => {
    const onOpenPage = vi.fn();
    const answers: ((_id: string) => void)[] = [];
    const listWorkspaceNotes = vi.fn(() => new Promise((resolve) => {
      answers.push((id) => resolve({ ok: true, data: { notes: [{ id, title: 'Bread', journalId: 'journal-1' }] } }));
    }));
    renderEditor([source], { onOpenPage }, undefined, createTestApi({ listWorkspaceNotes: listWorkspaceNotes as never }));
    const link = screen.getByRole('button', { name: 'Wikilink' });
    fireEvent.click(link);
    fireEvent.click(link);
    answers[1]!('second');
    await waitFor(() => expect(onOpenPage).toHaveBeenCalledWith('second'));
    answers[0]!('first');
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(onOpenPage).toHaveBeenCalledTimes(1);
  });

  it('names the writing surface so it can be found and announced', () => {
    renderEditor();
    expect(screen.getByRole('textbox', { name: 'Journal entry' })).toBeInTheDocument();
  });

  it('opens the nested cited passage from Sources and the clicked inline citation with its occurrence', () => {
    renderEditor([source], []);
    fireEvent.click(screen.getByRole('button', { name: 'Show conversation and highlights' }));
    fireEvent.click(screen.getByRole('tab', { name: /Sources/ }));
    fireEvent.click(screen.getByRole('button', { name: /1 source/ }));
    fireEvent.click(screen.getAllByRole('button', { name: /View passage/ })[1]!);

    let reader = screen.getByTestId('source-reader');
    expect(reader).toHaveAttribute('data-chunk', 'chunk-secondary');
    expect(reader).toHaveAttribute('data-page', '7');
    expect(reader).toHaveAttribute('data-content', 'The result is clear [2]. A second claim [2].');

    fireEvent.click(screen.getByRole('button', { name: 'Inline citation [2]' }));
    reader = screen.getByTestId('source-reader');
    expect(reader).toHaveAttribute('data-chunk', 'chunk-main');
    expect(reader).toHaveAttribute('data-occurrence', '0');

    fireEvent.click(screen.getByRole('button', { name: 'Second inline citation [2]' }));
    reader = screen.getByTestId('source-reader');
    expect(reader).toHaveAttribute('data-occurrence', '1');
  });

  it('uses document identity when two sources reuse a web chunk ID', () => {
    const secondSource = {
      ...source,
      documentId: 'doc-2',
      fileName: 'Second study.pdf',
      filePath: 'https://example.org/second-study',
      citationId: 3,
    };
    renderEditor([source, secondSource]);
    fireEvent.click(screen.getByRole('button', { name: 'Show conversation and highlights' }));
    fireEvent.click(screen.getByRole('tab', { name: /Sources/ }));
    fireEvent.click(screen.getByRole('button', { name: /2 sources/ }));
    fireEvent.click(screen.getAllByRole('button', { name: /View passage/ })[2]!);

    expect(screen.getByTestId('source-reader')).toHaveAttribute('data-document', 'doc-2');
  });

  it('opens the exact saved snapshot when the same document reuses a chunk ID', () => {
    const sharedOpening = 'This saved passage starts with exactly the same wording. '.repeat(2);
    const firstSnapshot = {
      ...source,
      chunkExcerpts: [
        { chunkId: 'chunk-main', excerpt: 'Original main excerpt', score: 0.9, pageNumber: 4 },
        { chunkId: 'chunk-secondary', excerpt: `${sharedOpening}original ending`, score: 0.8, pageNumber: 10 },
      ],
    };
    const laterSnapshot = {
      ...source,
      citationId: 4,
      content: 'Later snapshot main excerpt',
      chunkExcerpts: [
        { chunkId: 'chunk-main', excerpt: 'Later snapshot main excerpt', score: 0.9, pageNumber: 4 },
        { chunkId: 'chunk-secondary', excerpt: `${sharedOpening}later ending`, score: 0.8, pageNumber: 11 },
      ],
    };
    renderEditor([firstSnapshot, laterSnapshot]);
    fireEvent.click(screen.getByRole('button', { name: 'Show conversation and highlights' }));
    fireEvent.click(screen.getByRole('tab', { name: /Sources/ }));
    fireEvent.click(screen.getByRole('button', { name: /1 source/ }));
    fireEvent.click(screen.getAllByRole('button', { name: /View passage/ })[3]!);

    const reader = screen.getByTestId('source-reader');
    expect(reader).toHaveAttribute('data-page', '11');
    expect(reader).toHaveAttribute('data-passage', `${sharedOpening}later ending`);
  });

  it('shows CitationCard hover card for inline note citations and opens reader with backend number and cites relation across occurrences', () => {
    renderEditor(
      [{ ...source, citationId: 1 }],
      [{ number: 2, support: { relation: 'cites', anchors: [{ exact: 'Main excerpt', span: null }] } }],
    );

    const first = screen.getByRole('button', { name: 'Inline citation [2]' });
    fireEvent.mouseEnter(first);
    const firstCard = screen.getByRole('group', { name: 'Source 2, cited (not checked) in Study.pdf' });
    expect(firstCard).toHaveTextContent('Main excerpt');
    expect(firstCard.textContent).not.toContain('“');

    fireEvent.mouseLeave(first);
    expect(screen.queryByRole('group', { name: 'Source 2, cited (not checked) in Study.pdf' })).not.toBeInTheDocument();

    const second = screen.getByRole('button', { name: 'Second inline citation [2]' });
    fireEvent.mouseEnter(second);
    const secondCard = screen.getByRole('group', { name: 'Source 2, cited (not checked) in Study.pdf' });
    expect(secondCard).toHaveTextContent('Main excerpt');
    fireEvent.mouseLeave(second);

    fireEvent.click(second);
    const reader = screen.getByTestId('source-reader');
    expect(reader).toHaveAttribute('data-citation-id', '2');
    expect(reader).toHaveAttribute('data-relation', 'cites');
    expect(reader).toHaveAttribute('data-anchor-exact', 'Main excerpt');
    expect(reader).toHaveAttribute('data-occurrence', '');
  });
});
