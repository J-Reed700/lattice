import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, renderHook, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';


import { learningSourcesKey } from '@/features/learning/api/learningQueryKeys';
import { resetSourceRecheckStore } from '@/features/learning/sources/sourceRecheckStore';
import { SOURCE_PAGE_SIZE_KEY, SourcesPanel } from '@/features/learning/sources/SourcesPanel';
import { useAddLearningWebSource } from '@/features/learning/sources/useLearningSources';
import { learningProgramKey, LEARNING_PROGRAMS_KEY } from '@/features/learning/workspace/useLearningStudio';
import { ReaderPane } from '@/features/reading/components/ReaderPane';
import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import { useReaderStore } from '@/features/reading/stores/readerStore';
import type { LearningSourceVersionDto, LearningSourceWorkspaceDto } from '@/lib/bindings';
import type { DocumentMetadata } from '@/types/fileBrowser';

// The docked reader's body asks the conversations store which chat it sits beside; none here.
vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (selector: (_state: unknown) => unknown) =>
    selector({ activeConversationId: null, conversations: [], spaces: [], selectedSpaceId: null, messageVerification: new Map(), loadConversationLinkedDocuments: vi.fn() }),
}));

const mocks = vi.hoisted(() => ({
  workspace: vi.fn(), version: vi.fn(), search: vi.fn(), addWeb: vi.fn(), addDocument: vi.fn(), addText: vi.fn(),
  refresh: vi.fn(), adopt: vi.fn(), policy: vi.fn(), documents: vi.fn(), refreshFiles: vi.fn(),
}));

vi.mock('@/lib/api', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/api')>()), default: {
  listConversationSpaces: async () => ({ ok: true, data: [] }),
  listSpaceDocuments: async () => ({ ok: true, data: mocks.documents().map((doc: { id: string; fileName: string }) => ({ documentId: doc.id, fileName: doc.fileName, category: null, modifiedAt: null })) }),
  getLearningSourceWorkspace: mocks.workspace,
  getLearningSourceVersion: mocks.version,
  searchLearningSources: mocks.search,
  addLearningWebSource: mocks.addWeb,
  addLearningDocumentSource: mocks.addDocument,
  addLearningTextSource: mocks.addText,
  refreshLearningSource: mocks.refresh,
  adoptLearningSourceVersion: mocks.adopt,
  updateLearningSourcePolicy: mocks.policy,
  // The trust section reads each source's level; none is judged here.
  getLearningSourceTrust: async () => ({ ok: true, data: { sources: [], claim: null } }),
  getLearningProgram: vi.fn(), listLearningPrograms: vi.fn(),
} }));


const activeText = {
  id: 'version-1', versionNumber: 1, title: 'Field notes', publisher: 'Open Archive', resolvedUrl: 'https://archive.example/field',
  excerpt: 'A saved passage about careful observation.', contentSha256: 'sha256-a', wordCount: 9, truncated: false,
  extractionVersion: 'reader-1', acquiredAt: 1_790_000_000_000, snapshotHash: null,
};
const pendingText = { ...activeText, id: 'version-2', versionNumber: 2, title: 'Field notes revised', excerpt: 'A revised passage about careful observation.', contentSha256: 'sha256-b', acquiredAt: 1_790_100_000_000 };
const source = {
  id: 'source-1', kind: 'web' as const, addedBy: 'user' as const, origin: 'web', requestedUrl: 'https://archive.example/field', freshnessPolicy: 'manual' as const,
  activeVersionId: 'version-1', pendingVersionId: 'version-2', revision: 4, deletedAt: null, deletionReason: null, activeVersion: activeText, pendingVersion: pendingText,
  versions: [pendingText, activeText], latestCheck: { operationId: 'check-1', status: 'update_available' as const, checkedAt: 1_790_100_000_000, activeDigest: 'sha256-a', pendingVersionId: 'version-2', message: null },
  checks: [], createdAt: 1_790_000_000_000, updatedAt: 1_790_100_000_000,
};
const workspace: LearningSourceWorkspaceDto = { programId: 'program-1', recheck: null, sources: [source] };
const version: LearningSourceVersionDto = {
  sourceId: 'source-1', version: activeText,
  fullText: 'A saved passage about careful observation.\n\nA full second paragraph from the captured text.',
  usage: [{ lessonId: 'lesson-1', lessonTitle: 'Observe closely', referenceKind: 'lesson_block', referenceTitle: 'Evidence' }],
};
const doc: DocumentMetadata = { id: 'doc-1', fileName: 'Field guide.pdf', filePath: '/Field guide.pdf', fileType: 'pdf', category: 'document', language: 'en', modifiedAt: '', indexedAt: '', wordCount: 420, web: false, typeBucket: 'PDF' };
const ok = <T,>(data: T) => ({ ok: true as const, data });
const fail = (error: string, code?: string) => ({ ok: false as const, error, ...(code ? { details: { code } } : {}) });

function renderSources(initial = workspace, openedVersion = version, onOpenReview?: () => void) {
  mocks.workspace.mockResolvedValue(ok(initial));
  mocks.version.mockResolvedValue(ok(openedVersion));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity }, mutations: { retry: false } } });
  return render(<QueryClientProvider client={client}><MemoryRouter><SourcesPanel programId="program-1" onOpenReview={onOpenReview} /><ReaderPane rowWidth={1728} availableWidth={1468} resetKey="sources" /></MemoryRouter></QueryClientProvider>);
}

describe('Learning Studio Sources workspace', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    resetSourceRecheckStore();
    useCitationDisplayStore.setState({ visible: true });
    useReaderStore.setState({ session: null, resolvedLocations: new Map() });
    mocks.documents.mockReturnValue([doc]);
    mocks.search.mockResolvedValue(ok([]));
  });

  it('opens an exact saved version with immutable provenance, usage, and version history', async () => {
    renderSources();
    expect(await screen.findByText('A saved passage about careful observation.')).toBeVisible();
    expect(await screen.findByText(/sha256-a/)).toBeVisible();
    expect(screen.getByText('Observe closely')).toBeVisible();
    expect(screen.getByText(/Version 1 · captured/)).toBeVisible();
    expect(screen.getByText('Update available · saved edition stays active')).toBeVisible();
    // Who brought the source in, in words, on the list row and the open source.
    expect(screen.getAllByText('Added by you')).toHaveLength(2);
    await userEvent.setup().selectOptions(screen.getByRole('combobox', { name: 'Source version history' }), 'version-2');
    await waitFor(() => expect(mocks.version).toHaveBeenCalledWith({ programId: 'program-1', sourceId: 'source-1', versionId: 'version-2' }));
  });

  it('offers the pages the gate refused and the research no lesson cites for the user to remove', async () => {
    renderSources({
      ...workspace,
      notSources: [{ sourceId: 'source-login', revision: 3, title: 'Sign in', url: 'https://access.example.com/login', reason: 'login page, 65 words' }],
      unusedResearch: [{ sourceId: 'source-stale', revision: 7, title: 'Parsing guide', url: 'https://docs.example.org/parsing', reason: null }],
    });

    const refused = await screen.findByRole('region', { name: 'Pages that are not sources' });
    expect(within(refused).getByText('login page, 65 words')).toBeVisible();
    const research = screen.getByRole('region', { name: 'Added by research for a statement that no longer needs it' });
    expect(within(research).getByText('Parsing guide')).toBeVisible();
  });

  it('offers nothing to remove when the library holds no refused page and no unused research', async () => {
    renderSources();
    await screen.findByText('A saved passage about careful observation.');
    expect(screen.queryByTestId('source-cleanup')).not.toBeInTheDocument();
  });

  it('renders legacy web snapshots as a formatted reader and keeps the exact capture available', async () => {
    const saved = {
      ...version,
      version: { ...version.version, wordCount: 24, extractionVersion: 'web_reference_v1' },
      fullText: '# Build cache\n\nCargo stores output in the target directory. By default,\nthis is inside the workspace.\n\n | Directory | Description\n\n | target/debug/ | Development output\n\nThe cross target lives at target/<triple>/debug/.',
    };
    const { container } = renderSources(workspace, saved);

    // The library shows the opening of the formatted text, not the raw capture.
    const preview = await screen.findByRole('region', { name: 'Saved source' });
    const opening = within(preview).getAllByText(/Cargo stores output in the target directory\. By default, this is inside the workspace\./).find((element) => element.tagName === 'P');
    expect(opening).toBeVisible();
    expect(within(preview).getByText(/24 words/)).toBeVisible();
    expect(container.querySelector('pre')).not.toBeVisible();

    // The docked reader shows the same formatted text.
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Open in reader' }));
    const reader = await screen.findByRole('complementary', { name: 'Source reader' });
    expect(await within(reader).findByText('Cargo stores output in the target directory. By default, this is inside the workspace.')).toBeVisible();
    expect(useReaderStore.getState().session).toMatchObject({ ownerKey: 'sources:program-1', citing: false });
    // Markup-like text reads as written (the reader draws Markdown, not HTML), and the repaired table is a table.
    expect(await within(reader).findByText('The cross target lives at target/<triple>/debug/.')).toBeVisible();
    expect(reader.textContent).not.toMatch(/&lt;|&gt;/);
    const table = within(reader).getByRole('table');
    expect(within(table).getAllByRole('columnheader').map((cell) => cell.textContent)).toEqual(['Directory', 'Description']);
    expect(within(table).getAllByRole('cell').map((cell) => cell.textContent)).toEqual(['target/debug/', 'Development output']);

    // The exact capture is still there, unformatted, for checking what evidence used.
    await user.click(within(preview).getByText('Exact capture'));
    expect(within(preview).getByText(/Saved text used for search and citations/)).toBeVisible();
    expect(container.querySelector('pre')).toHaveTextContent('By default, this is inside the workspace.');
    expect(container.querySelector('pre')?.textContent).toContain('By default,\nthis is inside the workspace.');
  });

  it('pages through a long library, remembers how many to show, and turns to a search match', async () => {
    const user = userEvent.setup();
    localStorage.removeItem(SOURCE_PAGE_SIZE_KEY);
    const many = Array.from({ length: 23 }, (_, index) => {
      const saved = { ...activeText, id: `version-${index + 10}`, title: `Archive ${index + 1}` };
      return { ...source, id: `source-${index + 10}`, activeVersionId: saved.id, activeVersion: saved, versions: [saved], pendingVersionId: index === 21 ? 'version-pending' : null, pendingVersion: null };
    });
    mocks.search.mockResolvedValue(ok(many.map((item, index) => ({ sourceId: item.id, versionId: item.activeVersionId, title: `Archive ${index + 1}`, excerpt: `match ${index + 1}` }))));
    renderSources({ programId: 'program-1', recheck: null, sources: many });

    const list = await screen.findByLabelText('Source list');
    const titles = () => within(list).getAllByRole('button').map((row) => row.textContent?.replace(/(Update available|Stored for offline reading)(Added by you)?$/, ''));
    await waitFor(() => expect(titles()).toHaveLength(10));
    expect(titles()[0]).toBe('Archive 1');
    expect(screen.getByText('1–10 of 23')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Previous page' })).toBeDisabled();

    await user.click(screen.getByRole('button', { name: 'Next page' }));
    expect(titles()[0]).toBe('Archive 11');
    await user.click(screen.getByRole('button', { name: 'Last page' }));
    expect(screen.getByText('21–23 of 23')).toBeVisible();
    expect(titles()).toEqual(['Archive 21', 'Archive 22', 'Archive 23']);
    expect(screen.getByRole('button', { name: 'Next page' })).toBeDisabled();

    // A narrower filter starts again at the first page.
    await user.click(screen.getByRole('button', { name: 'Updates' }));
    expect(titles()).toEqual(['Archive 22']);
    expect(screen.queryByRole('navigation', { name: 'Source pages' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'All' }));
    expect(titles()[0]).toBe('Archive 1');

    await user.selectOptions(screen.getByRole('combobox', { name: 'Sources per page' }), '25');
    expect(titles()).toHaveLength(23);
    expect(localStorage.getItem(SOURCE_PAGE_SIZE_KEY)).toBe('25');
    await user.selectOptions(screen.getByRole('combobox', { name: 'Sources per page' }), '10');

    // Opening a match from the search results turns the list to the page that holds it.
    await user.type(screen.getByRole('textbox', { name: 'Search saved source text' }), 'archive');
    await waitFor(() => expect(mocks.search).toHaveBeenCalledWith(expect.objectContaining({ query: 'archive' })), { timeout: 5_000 });
    await user.click(await screen.findByText('match 22'));
    expect(titles()).toEqual(['Archive 21', 'Archive 22', 'Archive 23']);
    expect(within(list).getByRole('button', { name: /Archive 22/ })).toHaveAttribute('aria-current', 'true');
  }, 20_000);

  it('supports paste text and retries a lost response with the exact same operation and version ids', async () => {
    const user = userEvent.setup();
    mocks.addText.mockResolvedValueOnce(fail('Connection interrupted')).mockResolvedValueOnce(ok({ ...workspace, sources: [] }));
    renderSources({ programId: 'program-1', recheck: null, sources: [] });
    await user.click(await screen.findByRole('button', { name: 'Add material' }));
    await user.click(screen.getByRole('button', { name: 'Paste text' }));
    expect(screen.getByLabelText('Title')).toHaveFocus();
    await user.type(screen.getByLabelText('Title'), 'Personal field notes');
    await user.type(screen.getByLabelText('Saved text'), 'A learner-authored saved excerpt.');
    await user.click(screen.getByRole('button', { name: 'Save source' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Connection interrupted');
    const firstRequest = mocks.addText.mock.calls[0][0];
    expect(firstRequest.operationId).toMatch(/^[0-9a-f]{8}-[0-9a-f-]{27}$/i);
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    await waitFor(() => expect(mocks.addText).toHaveBeenCalledTimes(2));
    expect(mocks.addText.mock.calls[1][0]).toEqual(firstRequest);
  });

  it('keeps the Add dialog open on Escape while a save is in flight', async () => {
    const user = userEvent.setup();
    let finish!: (value: ReturnType<typeof ok<LearningSourceWorkspaceDto>>) => void;
    mocks.addText.mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    renderSources({ programId: 'program-1', recheck: null, sources: [] });
    await user.click(await screen.findByRole('button', { name: 'Add material' }));
    await user.click(screen.getByRole('button', { name: 'Paste text' }));
    await user.type(screen.getByLabelText('Title'), 'Notes');
    await user.type(screen.getByLabelText('Saved text'), 'An excerpt.');
    await user.click(screen.getByRole('button', { name: 'Save source' }));
    await waitFor(() => expect(mocks.addText).toHaveBeenCalledTimes(1));
    await user.keyboard('{Escape}');
    expect(screen.getByLabelText('Title')).toBeVisible();
    finish(ok({ ...workspace, sources: [] }));
    await waitFor(() => expect(screen.queryByLabelText('Title')).not.toBeInTheDocument());
  });

  it('adding a source checks the waiting statements and links to the review', async () => {
    const user = userEvent.setup();
    const openReview = vi.fn();
    const recheck = { lessons: 1, tried: 33, verified: 12, notVerified: 18, noPassage: 3, stopped: null };
    mocks.addText.mockResolvedValueOnce(ok({ ...workspace, recheck }));
    renderSources({ programId: 'program-1', recheck: null, sources: [] }, version, openReview);
    await user.click(await screen.findByRole('button', { name: 'Add material' }));
    await user.click(screen.getByRole('button', { name: 'Paste text' }));
    await user.type(screen.getByLabelText('Title'), 'Parish register, 1740–1760');
    await user.type(screen.getByLabelText('Saved text'), 'Baptisms recorded in the parish between 1740 and 1760.');
    await user.click(screen.getByRole('button', { name: 'Save source' }));
    expect(await screen.findByText('Checked 33 waiting statements against it: 12 verified.')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Open the review' }));
    expect(openReview).toHaveBeenCalledTimes(1);
  });

  it('adds a web page with an explicit policy and offers opening in the reader', async () => {
    const user = userEvent.setup();
    mocks.addWeb.mockResolvedValue(ok(workspace));
    renderSources({ programId: 'program-1', recheck: null, sources: [] });
    await user.click(await screen.findByRole('button', { name: 'Add material' }));
    await user.type(screen.getByLabelText('Web address'), 'https://example.org/article');
    await user.selectOptions(screen.getByLabelText('Freshness policy'), 'before_use');
    await user.click(screen.getByRole('button', { name: 'Save source' }));
    await waitFor(() => expect(mocks.addWeb).toHaveBeenCalledTimes(1));
    expect(mocks.addWeb.mock.calls[0][0]).toMatchObject({ url: 'https://example.org/article', freshnessPolicy: 'before_use' });
    const openReaderButtons = await screen.findAllByRole('button', { name: /Open in reader/i });
    expect(openReaderButtons.length).toBeGreaterThan(0);
    expect(openReaderButtons[0]).toBeVisible();
  });

  it('refreshes the source workspace and program citation cache after a source write', async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const invalidate = vi.spyOn(client, 'invalidateQueries');
    mocks.addWeb.mockResolvedValue(ok(workspace));
    const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
    const { result } = renderHook(() => useAddLearningWebSource(), { wrapper });
    await result.current.mutateAsync({ operationId: 'op-1', sourceId: 'source-2', versionId: 'version-3', programId: 'program-1', url: 'https://example.org', freshnessPolicy: 'manual' });
    expect(client.getQueryData(learningSourcesKey('program-1'))).toEqual(workspace);
    expect(invalidate).toHaveBeenCalledWith({ queryKey: learningProgramKey('program-1') });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: LEARNING_PROGRAMS_KEY });
  });

  it('adds indexed Library documents from the existing Library query, including multi-select', async () => {
    const user = userEvent.setup();
    const doc2: DocumentMetadata = { ...doc, id: 'doc-2', fileName: 'Botany atlas.pdf', filePath: '/Botany atlas.pdf' };
    mocks.documents.mockReturnValue([doc, doc2]);
    mocks.addDocument.mockResolvedValue(ok(workspace));
    renderSources({ programId: 'program-1', recheck: null, sources: [] });
    await user.click(await screen.findByRole('button', { name: 'Add material' }));
    await user.click(screen.getByRole('button', { name: 'Library document' }));
    await user.click(await screen.findByRole('checkbox', { name: 'Field guide.pdf' }));
    await user.click(screen.getByRole('checkbox', { name: 'Botany atlas.pdf' }));
    await user.click(screen.getByRole('button', { name: 'Save source' }));
    await waitFor(() => expect(mocks.addDocument).toHaveBeenCalledTimes(2));
    expect(mocks.addDocument).toHaveBeenNthCalledWith(
      1,
      expect.objectContaining({ documentId: 'doc-1', programId: 'program-1' }),
      expect.objectContaining({ checkWaiting: true }),
    );
    expect(mocks.addDocument).toHaveBeenNthCalledWith(
      2,
      expect.objectContaining({ documentId: 'doc-2', programId: 'program-1' }),
      expect.objectContaining({ checkWaiting: true }),
    );
  });

  it('searches only stored text, opens the exact matching historical version, and changes freshness policy', async () => {
    const user = userEvent.setup();
    mocks.search.mockResolvedValue(ok([{ sourceId: 'source-1', versionId: 'version-1', title: 'Field notes', excerpt: '…careful observation…' }]));
    mocks.policy.mockResolvedValue(ok(workspace));
    renderSources();
    await user.type(await screen.findByRole('textbox', { name: 'Search saved source text' }), 'observation');
    await waitFor(() => expect(mocks.search).toHaveBeenCalledWith({ programId: 'program-1', query: 'observation', limit: 200 }));
    expect(await mocks.search.mock.results.at(-1)?.value).toEqual(ok([{ sourceId: 'source-1', versionId: 'version-1', title: 'Field notes', excerpt: '…careful observation…' }]));
    expect(await screen.findByText('Matches in saved text')).toBeVisible();
    expect(mocks.search).toHaveBeenCalledWith({ programId: 'program-1', query: 'observation', limit: 200 });
    await user.click(screen.getByRole('button', { name: /Field notes.*careful observation/ }));
    await user.selectOptions(screen.getByLabelText('Freshness policy'), 'fixed');
    await waitFor(() => expect(mocks.policy).toHaveBeenCalledWith(expect.objectContaining({ sourceId: 'source-1', freshnessPolicy: 'fixed', expectedRevision: 4 })));
  });

  it('adopts a pending version explicitly and continues to describe check time accurately', async () => {
    const user = userEvent.setup();
    mocks.adopt.mockResolvedValue(ok({ ...workspace, sources: [{ ...source, activeVersionId: 'version-2', pendingVersionId: null, activeVersion: pendingText, pendingVersion: null, revision: 5 }] }));
    renderSources();
    await user.click(await screen.findByRole('button', { name: 'Review update' }));
    await user.click(screen.getByRole('button', { name: 'Adopt this version' }));
    await waitFor(() => expect(mocks.adopt).toHaveBeenCalledWith(expect.objectContaining({ versionId: 'version-2', expectedRevision: 4 })));
    expect(await screen.findByText(/A changed representation was adopted/)).toBeVisible();
  });

  it('pauses after a conflict reported by the backend and reloads current source state', async () => {
    const user = userEvent.setup();
    mocks.policy.mockResolvedValueOnce(fail('Source changed; reload and retry.', 'CONFLICT')).mockResolvedValueOnce(ok(workspace));
    renderSources();
    await user.selectOptions(await screen.findByLabelText('Freshness policy'), 'fixed');
    expect(await screen.findByText(/Reload the latest version/)).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Reload sources' }));
    await waitFor(() => expect(mocks.workspace).toHaveBeenCalledTimes(2));
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('treats a message that merely says the source changed as a plain error with Try again', async () => {
    const user = userEvent.setup();
    mocks.policy.mockResolvedValueOnce(fail('Source changed; reload and retry.'));
    renderSources();
    await user.selectOptions(await screen.findByLabelText('Freshness policy'), 'fixed');
    expect(await screen.findByRole('alert')).toHaveTextContent('Source changed; reload and retry.');
    expect(screen.getByRole('button', { name: 'Try again' })).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Reload sources' })).not.toBeInTheDocument();
  });

  it('serializes mutations so another source action cannot start while a check is in flight', async () => {
    const user = userEvent.setup();
    let finish!: (value: ReturnType<typeof ok<LearningSourceWorkspaceDto>>) => void;
    mocks.refresh.mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    renderSources();
    await user.click(await screen.findByRole('button', { name: 'Check for changes' }));
    await waitFor(() => expect(mocks.refresh).toHaveBeenCalledTimes(1));
    expect(screen.getByRole('button', { name: 'Add material' })).toBeDisabled();
    expect(screen.getByLabelText('Freshness policy')).toBeDisabled();
    finish(ok(workspace));
    await waitFor(() => expect(screen.getByRole('button', { name: 'Add material' })).toBeEnabled());
  });

  it('offers a failed-check retry with the same operation after selecting another source', async () => {
    const user = userEvent.setup();
    const secondVersion = { ...activeText, id: 'version-3', title: 'Second archive' };
    const second = { ...source, id: 'source-2', pendingVersionId: null, pendingVersion: null, requestedUrl: 'https://archive.example/second', activeVersionId: 'version-3', activeVersion: secondVersion, versions: [secondVersion] };
    const multi = { programId: 'program-1', recheck: null, sources: [source, second] };
    mocks.refresh.mockResolvedValueOnce(fail('Temporary network error')).mockResolvedValueOnce(ok(multi));
    renderSources(multi);
    await user.click(await screen.findByRole('button', { name: 'Check for changes' }));
    expect(await screen.findByRole('button', { name: 'Try again' })).toBeVisible();
    const first = mocks.refresh.mock.calls[0][0];
    await user.click(screen.getByRole('button', { name: /Second archive/ }));
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    await waitFor(() => expect(mocks.refresh).toHaveBeenCalledTimes(2));
    expect(mocks.refresh.mock.calls[1][0]).toEqual(first);
  });

  it('supports accessible add-mode focus, Escape, and focus restoration; the narrow flow remains stacked', async () => {
    const user = userEvent.setup();
    renderSources();
    const trigger = await screen.findByRole('button', { name: 'Add material' });
    expect(await screen.findByLabelText('Freshness policy')).toHaveClass('w-full', 'min-w-0', 'max-w-full');
    await user.click(trigger);
    expect(screen.getByLabelText('Web address')).toHaveFocus();
    await user.click(screen.getByRole('button', { name: 'Paste text' }));
    await waitFor(() => expect(screen.getByLabelText('Title')).toHaveFocus());
    await user.keyboard('{Escape}');
    await waitFor(() => expect(trigger).toHaveFocus());
    const grid = screen.getByTestId('learning-sources-workspace').querySelector(':scope > .grid');
    expect(grid).toHaveClass('lg:grid-cols-[minmax(230px,0.36fr)_minmax(0,1fr)]');
    expect(grid).not.toHaveClass('grid-cols-2');
  });

  it('keeps loading, empty, and failure states distinct', async () => {
    mocks.workspace.mockReturnValue(new Promise(() => undefined));
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const loading = render(<QueryClientProvider client={client}><SourcesPanel programId="program-1" /></QueryClientProvider>);
    expect(screen.getByRole('status')).toHaveTextContent('Opening the source library');
    loading.unmount();
    mocks.workspace.mockResolvedValue(ok({ programId: 'program-1', recheck: null, sources: [] }));
    renderSources({ programId: 'program-1', recheck: null, sources: [] });
    expect(await screen.findByText('No materials have been saved to this program yet.')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Add first material' })).toBeVisible();
  });

  it('shows a retryable workspace error instead of an empty library', async () => {
    mocks.workspace.mockRejectedValueOnce(new Error('Could not read source library')).mockResolvedValueOnce(ok({ programId: 'program-1', recheck: null, sources: [] }));
    renderSources();
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not read source library');
    await userEvent.setup().click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('No materials have been saved to this program yet.')).toBeVisible();
  });

  it('preserves live waiting-statement recheck progress and Open the review banner across unmount and remount', async () => {
    const user = userEvent.setup();
    let emitProgress: ((update: { stage: 'checking'; done: number; total: number; statement: string }) => void) | undefined;
    let finishAdd!: (value: unknown) => void;
    mocks.workspace.mockResolvedValue(ok(workspace));
    mocks.version.mockResolvedValue(ok(version));
    mocks.addWeb.mockImplementation((_req: unknown, check?: { onProgress?: (u: { stage: 'checking'; done: number; total: number; statement: string }) => void }) => {
      emitProgress = check?.onProgress;
      return new Promise((resolve) => { finishAdd = resolve; });
    });

    const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity }, mutations: { retry: false } } });
    const onOpenReview = vi.fn();
    const view1 = render(<QueryClientProvider client={client}><MemoryRouter><SourcesPanel programId="program-1" onOpenReview={onOpenReview} /><ReaderPane rowWidth={1728} availableWidth={1468} resetKey="sources" /></MemoryRouter></QueryClientProvider>);
    await user.click(await screen.findByRole('button', { name: 'Add material' }));
    await user.type(screen.getByLabelText('Web address'), 'https://example.org/notes');
    await user.click(screen.getByRole('button', { name: 'Save source' }));
    emitProgress?.({ stage: 'checking', done: 1, total: 4, statement: 'Cells divide by mitosis.' });
    view1.unmount();

    const view2 = render(<QueryClientProvider client={client}><MemoryRouter><SourcesPanel programId="program-1" onOpenReview={onOpenReview} /><ReaderPane rowWidth={1728} availableWidth={1468} resetKey="sources" /></MemoryRouter></QueryClientProvider>);
    expect(await screen.findByText('Checking statement 2 of 4: Cells divide by mitosis.')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Add material' })).toBeDisabled();

    finishAdd(ok({
      ...workspace,
      recheck: { tried: 4, verified: 4, notVerified: 0, noPassage: 0, stopped: null, heldLessons: 1 },
    }));

    const reviewBtn = await screen.findByRole('button', { name: 'Open the review' });
    expect(reviewBtn).toBeVisible();
    view2.unmount();

    render(<QueryClientProvider client={client}><MemoryRouter><SourcesPanel programId="program-1" onOpenReview={onOpenReview} /><ReaderPane rowWidth={1728} availableWidth={1468} resetKey="sources" /></MemoryRouter></QueryClientProvider>);
    await user.click(await screen.findByRole('button', { name: 'Open the review' }));
    expect(onOpenReview).toHaveBeenCalledTimes(1);
  });
});
