import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { resetBatchFileImportWorkflow } from '@/features/files/hooks/batchFileImportWatcher';
import { JOB_STATUS_EVENT } from '@/features/jobs/api';

import { BatchFileImport } from './BatchFileImport';

type DragDropPayload = { type: 'over' | 'drop' | 'leave'; paths?: string[] };

const mocks = vi.hoisted(() => ({
  selectFiles: vi.fn(),
  getBatchJobStatus: vi.fn(),
  jobEvents: new Set<(event: { payload: { id: string } }) => void>(),
  startBatchImport: vi.fn(),
  cancelBatchImport: vi.fn(),
  getOperation: vi.fn(),
  operations: new Map(),
  historyError: undefined as string | undefined,
  collectionActions: { addDocuments: vi.fn() },
  collectionsQuery: { data: [] as unknown[], error: null as Error | null, refetch: vi.fn() },
  spaces: [] as unknown[],
  selectedSpaceId: null as string | null,
  toast: { error: vi.fn(), success: vi.fn(), info: vi.fn() },
  dragHandler: null as null | ((event: { payload: DragDropPayload }) => void),
  onDragDropEvent: vi.fn(),
  unlisten: vi.fn(),
}));

vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ onDragDropEvent: mocks.onDragDropEvent }) }));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn((event: string, handler: (event: { payload: { id: string } }) => void) => {
    if (event === JOB_STATUS_EVENT) {
      mocks.jobEvents.add(handler);
      return Promise.resolve(() => mocks.jobEvents.delete(handler));
    }
    return Promise.resolve(() => {});
  }),
}));
vi.mock('@/features/files/hooks/useIndexing', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/features/files/hooks/useIndexing')>()),
  useIndexing: () => ({
    startBatchImport: mocks.startBatchImport,
    cancelBatchImport: mocks.cancelBatchImport,
    getOperation: mocks.getOperation,
    operations: mocks.operations,
    historyError: mocks.historyError,
  }),
}));
vi.mock('@/hooks/useToast', () => ({ useToast: () => ({ toast: mocks.toast }) }));
vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (select: (state: { selectedSpaceId: string | null }) => unknown) => select({ selectedSpaceId: mocks.selectedSpaceId }),
}));
vi.mock('@/features/files/hooks/useCustomCollectionsQuery', () => ({
  useCustomCollectionsQuery: () => mocks.collectionsQuery,
  useCustomCollectionActions: () => mocks.collectionActions,
}));
vi.mock('@/features/spaces/api/queries', () => ({ useSpacesQuery: () => ({ data: mocks.spaces, isLoading: false }) }));
vi.mock('@/lib/api', () => ({ default: { selectMultipleFiles: mocks.selectFiles, getBatchJobStatus: mocks.getBatchJobStatus } }));

const renderImport = (props: Parameters<typeof BatchFileImport>[0] = {}) =>
  render(<TooltipProvider><BatchFileImport {...props} /></TooltipProvider>);

/** Clicks and lets the async handler behind the button settle. */
const press = async (name: string) => {
  await act(async () => { fireEvent.click(screen.getByRole('button', { name })); });
};

const choose = async (paths: string[]) => {
  mocks.selectFiles.mockResolvedValueOnce(paths);
  await press('choose files');
};

const openRadixSelect = (label: string) => {
  const trigger = screen.getByRole('combobox', { name: label });
  fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false, pointerType: 'mouse' });
  return trigger;
};

const chooseRadixOption = (label: string, optionName: string) => {
  openRadixSelect(label);
  fireEvent.click(screen.getByRole('option', { name: optionName }));
};

const collection = (id: string, name: string, parentId: string | null = null, kind = 'manual') =>
  ({ id, name, kind, parentId, documentIds: [], createdAt: '', updatedAt: '' });

describe('BatchFileImport flows', () => {
  beforeAll(() => {
    Element.prototype.hasPointerCapture = () => false;
    Element.prototype.releasePointerCapture = () => {};
    Element.prototype.scrollIntoView = () => {};
  });

  beforeEach(() => {
    vi.clearAllMocks();
    resetBatchFileImportWorkflow();
    mocks.jobEvents.clear();
    mocks.getBatchJobStatus.mockResolvedValue({ ok: true, data: { status: 'processing', items: [] } });
    mocks.operations.clear();
    mocks.getOperation.mockReset();
    mocks.historyError = undefined;
    mocks.collectionsQuery = { data: [], error: null, refetch: vi.fn() };
    mocks.spaces = [];
    mocks.selectedSpaceId = null;
    mocks.dragHandler = null;
    mocks.onDragDropEvent.mockImplementation(async (handler: (event: { payload: DragDropPayload }) => void) => {
      mocks.dragHandler = handler;
      return mocks.unlisten;
    });
    mocks.startBatchImport.mockResolvedValue({ ok: true, data: 'job-1' });
    mocks.cancelBatchImport.mockResolvedValue({ ok: true, data: 1 });
    mocks.collectionActions.addDocuments.mockResolvedValue(undefined);
    vi.spyOn(console, 'error').mockImplementation(() => {});
    vi.spyOn(console, 'log').mockImplementation(() => {});
  });

  it('warns about earlier results it could not load', () => {
    mocks.historyError = 'history table locked';
    renderImport();
    expect(screen.getByRole('alert')).toHaveTextContent('Previous import results could not be loaded: history table locked.');
  });

  describe('adding files', () => {
    it('lists supported files once, of every kind', async () => {
      renderImport();
      const names = ['a.pdf', 'b.docx', 'c.rtf', 'd.odt', 'e.xlsx', 'f.pptx', 'g.txt', 'h.md', 'i.markdown', 'j.html', 'k.htm', 'l.csv', 'm.tsv', 'n.json', 'o.xml', 'p.py'];
      await choose([...names.map((name) => `/field-notes/${name}`), '/field-notes/a.pdf']);
      expect(screen.getByRole('heading', { name: `${names.length} files` })).toBeInTheDocument();
      expect(screen.getByRole('button', { name: `Import ${names.length} files` })).toBeEnabled();
    });

    it('names the files it cannot import', async () => {
      renderImport();
      await choose(['/a/one.exe', '/a/two.exe', '/a/three.exe', '/a/four.exe', '/a/ok.pdf']);
      expect(mocks.toast.error).toHaveBeenCalledWith('Unsupported file type(s): one.exe, two.exe, three.exe and 1 more');
      await choose(['/a/five.bin']);
      expect(mocks.toast.error).toHaveBeenLastCalledWith('Unsupported file type(s): five.bin');
      expect(screen.getByRole('heading', { name: '1 file' })).toBeInTheDocument();
    });

    it('reports a picker that failed', async () => {
      mocks.selectFiles.mockRejectedValueOnce(new Error('dialog unavailable'));
      renderImport();
      await press('choose files');
      expect(mocks.toast.error).toHaveBeenCalledWith("Couldn't choose files: dialog unavailable");
    });

    it('removes a file before import', async () => {
      renderImport();
      await choose(['/a/one.pdf', '/a/two.pdf']);
      fireEvent.click(screen.getAllByRole('button', { name: 'Remove file' })[0]);
      expect(screen.queryByText('one.pdf')).not.toBeInTheDocument();
      expect(screen.getByRole('heading', { name: '1 file' })).toBeInTheDocument();
    });

    it('reverses the order of several files', async () => {
      renderImport();
      await choose(['/a/one.pdf', '/a/two.pdf']);
      fireEvent.click(screen.getByRole('button', { name: 'Reverse order' }));
      await press('Import 2 files');
      expect(mocks.startBatchImport).toHaveBeenCalledWith(['/a/two.pdf', '/a/one.pdf'], undefined);
    });

    it('allows importing more than 100 files in one batch', async () => {
      renderImport();
      const paths = Array.from({ length: 120 }, (_v, i) => `/a/page-${i}.pdf`);
      await choose(paths);
      expect(screen.queryByRole('alert')).not.toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'Import 120 files' })).toBeEnabled();
      await press('Import 120 files');
      expect(mocks.startBatchImport).toHaveBeenCalledWith(paths, undefined);
    });
  });

  describe('dropping files', () => {
    const dataTransfer = (files: Array<{ name: string; path?: string }>) => ({ files: files.map((file) => Object.assign(new File([''], file.name), file.path ? { path: file.path } : {})) });

    it('highlights while dragging and adds files with a path', () => {
      const { container } = renderImport();
      const zone = container.querySelector('.border-dashed') as HTMLElement;
      fireEvent.dragOver(zone);
      expect(zone.className).toContain('border-accent');
      fireEvent.dragLeave(zone);
      expect(zone.className).not.toContain('border-accent');
      fireEvent.drop(zone, { dataTransfer: dataTransfer([{ name: 'moss.pdf', path: '/bryophytes/moss.pdf' }]) });
      expect(screen.getByText('moss.pdf')).toBeInTheDocument();
    });

    it('explains files dropped without a path', () => {
      const { container } = renderImport();
      const zone = container.querySelector('.border-dashed') as HTMLElement;
      fireEvent.drop(zone, { dataTransfer: dataTransfer([{ name: 'moss.pdf' }, { name: 'tool.exe' }]) });
      expect(mocks.toast.error).toHaveBeenCalledWith('Dropped file "moss.pdf" is missing a filesystem path. Please use the file picker.');
      expect(mocks.toast.error).toHaveBeenCalledWith('Unsupported file type: tool.exe');
    });

    it('takes drops from the window and stops listening on unmount', async () => {
      const { container, unmount } = renderImport();
      await waitFor(() => expect(mocks.dragHandler).not.toBeNull());
      const zone = container.querySelector('.border-dashed') as HTMLElement;
      act(() => mocks.dragHandler!({ payload: { type: 'over' } }));
      expect(zone.className).toContain('border-accent');
      act(() => mocks.dragHandler!({ payload: { type: 'leave' } }));
      expect(zone.className).not.toContain('border-accent');
      act(() => mocks.dragHandler!({ payload: { type: 'drop', paths: ['/lichens/usnea.md'] } }));
      expect(screen.getByText('usnea.md')).toBeInTheDocument();
      act(() => mocks.dragHandler!({ payload: { type: 'drop' } }));
      unmount();
      expect(mocks.unlisten).toHaveBeenCalled();
    });

    it('ignores window events after unmount and survives a missing bridge', async () => {
      const first = renderImport();
      await waitFor(() => expect(mocks.dragHandler).not.toBeNull());
      const handler = mocks.dragHandler!;
      first.unmount();
      handler({ payload: { type: 'over' } });
      mocks.onDragDropEvent.mockRejectedValueOnce(new Error('no window'));
      renderImport();
      await waitFor(() => expect(console.error).toHaveBeenCalledWith('[BatchFileImport] Failed to listen for file drops:', expect.any(Error)));
    });
  });

  describe('destination', () => {
    it('defaults to the space open in Chat and lists spaces', () => {
      mocks.selectedSpaceId = 's-bio';
      mocks.spaces = [{ id: 's-bio', name: 'Biology', icon: '🧬', isArchived: false }, { id: 's-old', name: 'Old', icon: null, isArchived: true }];
      renderImport();
      const trigger = openRadixSelect('Add to space');
      expect(trigger).toHaveTextContent('🧬 Biology');
      expect(screen.getByRole('option', { name: '🧬 Biology' })).toBeInTheDocument();
      expect(screen.getByRole('option', { name: 'Old (archived)' })).toBeInTheDocument();
      fireEvent.click(screen.getByRole('option', { name: 'None' }));
      expect(trigger).toHaveTextContent('None');
    });

    it('labels nested manual collections by their path, skipping snapshots and loops', () => {
      mocks.collectionsQuery.data = [
        collection('k1', 'Kitchen'),
        collection('k2', 'Breads', 'k1'),
        collection('k3', 'Loop A', 'k4'),
        collection('k4', 'Loop B', 'k3'),
        collection('k5', 'Orphan', 'gone'),
        collection('k6', 'Snapshot', null, 'snapshot'),
      ];
      renderImport();
      openRadixSelect('Add to collection');
      const options = screen.getAllByRole('option').map((option) => option.textContent);
      expect(options).toEqual(['None', 'Kitchen', 'Kitchen / Breads', 'Loop A / Loop B', 'Loop B / Loop A', 'Orphan']);
    });

    it('says when there are no collections', () => {
      renderImport();
      expect(screen.getByText('No collections yet')).toBeInTheDocument();
    });

    it('files completed documents into the chosen collection', async () => {
      mocks.collectionsQuery.data = [collection('k1', 'Kitchen')];
      const onImportComplete = vi.fn();
      renderImport({ onImportComplete });
      chooseRadixOption('Add to collection', 'Kitchen');
      await choose(['/a/one.pdf', '/a/two.pdf']);
      mocks.getOperation.mockReturnValue({
        id: 'job-1', status: 'completed', totalFiles: 2, processedFiles: 2, successfulFiles: 1, failedFiles: 1,
        items: [
          { target: '/a/one.pdf', status: 'completed', documentId: 'd1' },
          { target: '/a/two.pdf', status: 'failed', errorMessage: null },
        ],
      });
      await press('Import 2 files');
      await waitFor(() => expect(mocks.collectionActions.addDocuments).toHaveBeenCalledWith('k1', ['d1']));
      expect(onImportComplete).toHaveBeenCalledWith({ successful: 1, failed: 1 });
      expect(screen.getByText('Imported')).toBeInTheDocument();
      expect(screen.getByText('Failed — Import failed')).toBeInTheDocument();
    });

    it('reports documents that could not be filed into the collection', async () => {
      mocks.collectionsQuery.data = [collection('k1', 'Kitchen')];
      mocks.collectionActions.addDocuments.mockRejectedValueOnce(new Error('collection deleted'));
      renderImport();
      chooseRadixOption('Add to collection', 'Kitchen');
      await choose(['/a/one.pdf']);
      mocks.getOperation.mockReturnValue({
        id: 'job-1', status: 'error', error: 'worker crashed', totalFiles: 1, processedFiles: 1, successfulFiles: 1, failedFiles: 0,
        items: [{ target: '/a/one.pdf', status: 'completed', documentId: 'd1' }],
      });
      await press('Import 1 file');
      await waitFor(() => expect(mocks.toast.error).toHaveBeenCalledWith('Imported documents could not be added to the collection', { message: 'collection deleted' }));
    });

    it('still files completed documents into the chosen collection after navigating away mid-import', async () => {
      mocks.collectionsQuery.data = [collection('k1', 'Kitchen')];
      mocks.getOperation.mockReturnValue({
        id: 'job-unmounted',
        status: 'processing',
        totalFiles: 1,
        processedFiles: 0,
        successfulFiles: 0,
        failedFiles: 0,
        items: [{ target: '/a/one.pdf', status: 'processing' }],
      });
      mocks.startBatchImport.mockResolvedValueOnce({ ok: true, data: 'job-unmounted' });
      const { unmount } = renderImport();
      chooseRadixOption('Add to collection', 'Kitchen');
      await choose(['/a/one.pdf']);
      await press('Import 1 file');
      expect(mocks.collectionActions.addDocuments).not.toHaveBeenCalled();

      // User switches tabs or navigates away before the import completes.
      unmount();

      mocks.getBatchJobStatus.mockResolvedValue({
        ok: true,
        data: {
          status: 'completed',
          items: [{ target: '/a/one.pdf', status: 'completed', documentId: 'doc-99' }],
        },
      });
      await act(async () => {
        for (const handler of mocks.jobEvents) {
          handler({ payload: { id: 'job-unmounted' } });
        }
        await Promise.resolve();
      });

      await waitFor(() => expect(mocks.collectionActions.addDocuments).toHaveBeenCalledWith('k1', ['doc-99']));
    });

    it('retries a failed status read after unmount and cleans up on interrupted jobs without leaking listeners', async () => {
      vi.useFakeTimers();
      try {
        mocks.collectionsQuery.data = [collection('k1', 'Kitchen')];
        mocks.getOperation.mockReturnValue({
          id: 'job-retry',
          status: 'processing',
          totalFiles: 2,
          processedFiles: 0,
          successfulFiles: 0,
          failedFiles: 0,
          items: [
            { target: '/a/one.pdf', status: 'processing' },
            { target: '/a/two.pdf', status: 'pending' },
          ],
        });
        mocks.startBatchImport.mockResolvedValueOnce({ ok: true, data: 'job-retry' });
        mocks.getBatchJobStatus
          .mockResolvedValueOnce({ ok: false, error: 'transient db error 1' })
          .mockResolvedValueOnce({ ok: false, error: 'transient db error 2' })
          .mockResolvedValueOnce({
            ok: true,
            data: {
              status: 'interrupted',
              items: [
                { target: '/a/one.pdf', status: 'completed', documentId: 'doc-1' },
                { target: '/a/two.pdf', status: 'cancelled', documentId: null },
              ],
            },
          });

        const { unmount } = renderImport();
        chooseRadixOption('Add to collection', 'Kitchen');
        await choose(['/a/one.pdf', '/a/two.pdf']);
        await press('Import 2 files');
        unmount();

        await act(async () => {
          for (const handler of mocks.jobEvents) {
            handler({ payload: { id: 'job-retry' } });
          }
          await Promise.resolve();
        });
        expect(mocks.collectionActions.addDocuments).not.toHaveBeenCalled();

        await act(async () => {
          await vi.advanceTimersByTimeAsync(1000);
          await Promise.resolve();
        });

        expect(mocks.collectionActions.addDocuments).toHaveBeenCalledWith('k1', ['doc-1']);
        expect(mocks.jobEvents.size).toBe(0);
      } finally {
        vi.useRealTimers();
      }
    });
  });

  describe('starting an import', () => {
    it('fails every file when no job id comes back', async () => {
      mocks.startBatchImport.mockResolvedValueOnce({ ok: true, data: '' });
      renderImport();
      await choose(['/a/one.pdf']);
      await press('Import 1 file');
      expect(await screen.findByText('Failed — Import did not return a job ID')).toBeInTheDocument();
    });

    it('prefers the detailed reason for a refused import', async () => {
      mocks.startBatchImport.mockResolvedValueOnce({ ok: false, error: 'refused', details: { details: 'Disk is full' } });
      renderImport();
      await choose(['/a/one.pdf']);
      await press('Import 1 file');
      expect(await screen.findByText('Failed — Disk is full')).toBeInTheDocument();
    });

    it('sends the chosen space', async () => {
      mocks.spaces = [{ id: 's-bio', name: 'Biology', icon: null, isArchived: false }];
      renderImport();
      chooseRadixOption('Add to space', 'Biology');
      await choose(['/a/one.pdf']);
      await press('Import 1 file');
      expect(mocks.startBatchImport).toHaveBeenCalledWith(['/a/one.pdf'], 's-bio');
    });
  });

  describe('following a job', () => {
    /** The job reports `operation` from the moment it starts. */
    const startJob = async (operation: unknown, props: Parameters<typeof BatchFileImport>[0] = {}) => {
      mocks.getOperation.mockReturnValue(operation);
      renderImport(props);
      await choose(['/a/one.pdf', '/a/two.pdf']);
      await press('Import 2 files');
    };

    it('shows preparing progress before the job reports', async () => {
      await startJob(undefined);
      expect(screen.getByRole('status')).toHaveTextContent('0 of 2 files processed · 0%');
      expect(screen.getByText('Preparing PDFs and building search indexes…')).toBeInTheDocument();
    });

    it('marks every file imported when a job without items fully succeeds', async () => {
      const onImportComplete = vi.fn();
      await startJob({ id: 'job-1', status: 'completed', totalFiles: 2, processedFiles: 2, successfulFiles: 2, failedFiles: 0 }, { onImportComplete });
      await waitFor(() => expect(screen.getAllByText('Imported')).toHaveLength(2));
      expect(onImportComplete).toHaveBeenCalledWith({ successful: 2, failed: 0 });
    });

    it('keeps files uncertain when a job without items only partly succeeds', async () => {
      await startJob({ id: 'job-1', status: 'processing', totalFiles: 2, processedFiles: 1, successfulFiles: 1, failedFiles: 1, error: 'one file unreadable' });
      expect(screen.getAllByText('Queued')).toHaveLength(2);
      expect(screen.getByText('1 failed')).toBeInTheDocument();
      expect(within(screen.getByRole('status')).getByRole('alert')).toHaveTextContent('one file unreadable');
    });

    it('marks queued files cancelled once a cancelled job settles', async () => {
      await startJob({
        id: 'job-1', status: 'cancelled', totalFiles: 2, processedFiles: 1, successfulFiles: 1, failedFiles: 0,
        items: [{ target: '/a/one.pdf', status: 'completed' }, { target: '/a/two.pdf', status: 'cancelled' }],
      });
      await waitFor(() => expect(screen.getByText('Cancelled')).toBeInTheDocument());
      expect(screen.getByRole('button', { name: 'Start a new import' })).toBeInTheDocument();
    });

    it('fails the unfinished files when the job errors, offering a review', async () => {
      const onImportComplete = vi.fn();
      const onReviewFailures = vi.fn();
      await startJob({ id: 'job-1', status: 'error', error: null, totalFiles: 2, processedFiles: 0, successfulFiles: 0, failedFiles: 2 }, { onImportComplete, onReviewFailures });
      expect(await screen.findAllByText('Failed — Import failed')).toHaveLength(2);
      expect(screen.getByText('2 files failed. Details are saved in History.')).toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: 'Retry or replace failed files' }));
      expect(onReviewFailures).toHaveBeenCalled();
      expect(onImportComplete).toHaveBeenCalledWith({ successful: 0, failed: 2 });
    });

    it('counts a single failure in the singular', async () => {
      await startJob({
        id: 'job-1', status: 'completed', totalFiles: 2, processedFiles: 2, successfulFiles: 1, failedFiles: 1,
        items: [{ target: '/a/one.pdf', status: 'completed' }, { target: '/a/two.pdf', status: 'failed', errorMessage: 'Encrypted PDF' }],
      });
      expect(await screen.findByText('1 file failed. Details are saved in History.')).toBeInTheDocument();
    });
  });

  describe('cancel', () => {
    const running = async () => {
      mocks.getOperation.mockReturnValue({ id: 'job-1', status: 'processing', totalFiles: 2, processedFiles: 0, successfulFiles: 0, failedFiles: 0 });
      renderImport();
      await choose(['/a/one.pdf', '/a/two.pdf']);
      await press('Import 2 files');
    };

    it('cancels a running job', async () => {
      await running();
      await press('Cancel');
      expect(mocks.cancelBatchImport).toHaveBeenCalledWith('job-1');
      expect(mocks.toast.info).toHaveBeenCalledWith('Import cancelled');
    });

    it('reports a refused or failed cancel', async () => {
      await running();
      mocks.cancelBatchImport.mockResolvedValueOnce({ ok: false, error: 'job already finished' });
      await press('Cancel');
      expect(mocks.toast.error).toHaveBeenCalledWith("Couldn't cancel import: job already finished");
      mocks.cancelBatchImport.mockRejectedValueOnce(new Error('ipc closed'));
      await press('Cancel');
      expect(mocks.toast.error).toHaveBeenLastCalledWith("Couldn't cancel import: ipc closed");
    });

    it('closes when idle, or clears the list without a close handler', async () => {
      const onClose = vi.fn();
      const first = renderImport({ onClose });
      await press('Cancel');
      expect(onClose).toHaveBeenCalled();
      first.unmount();
      renderImport();
      await choose(['/a/one.pdf']);
      await press('Cancel');
      expect(screen.queryByText('one.pdf')).not.toBeInTheDocument();
    });
  });
});
