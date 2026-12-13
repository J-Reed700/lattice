import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';


import VaultAPI from '@/lib/api';
import { deferred } from '@/tests/deferred';

import { ToolsTab } from './ToolsTab';
import { chooseRadixOption } from '../radixSelectTestUtils';

const h = vi.hoisted(() => ({
  llm: { llmSettings: null as null | Record<string, unknown>, isLoading: false, saveLlmUpdates: vi.fn() },
  probe: vi.fn(),
  toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() },
  files: { saveTextFile: vi.fn(), openTextFile: vi.fn() },
}));

const JSON_FILTERS = [{ name: 'JSON', extensions: ['json'] }];

vi.mock('./useLlmSettings', () => ({ useLlmSettings: () => h.llm }));
vi.mock('@/features/settings/hooks/connectionProbes', () => ({ probeCustomTool: h.probe }));
vi.mock('@/stores/toastStore', () => ({ toast: h.toast }));
vi.mock('@/lib/api', () => ({ __esModule: true, VaultAPI: h.files, default: h.files }));

const tidesTool = {
  enabled: true,
  name: 'tide_tables',
  description: 'Look up tide times',
  endpoint: 'https://tides.example.org/search',
  queryParam: 'q',
  maxResultsParam: 'limit',
  defaultMaxResults: 5,
};

const withTools = (customTools: unknown[] = [tidesTool]) => {
  h.llm.llmSettings = { customTools };
};

describe('ToolsTab', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    h.files.saveTextFile.mockReset();
    h.files.openTextFile.mockReset();
    h.llm.isLoading = false;
    h.llm.saveLlmUpdates.mockResolvedValue(true);
    withTools();
  });

  it('waits for settings', () => {
    h.llm.llmSettings = null;
    render(<ToolsTab />);
    expect(screen.getByText('Loading…')).toBeInTheDocument();
    expect(screen.queryByText('Starter templates')).not.toBeInTheDocument();
  });

  it('links to Web Sources instead of rendering dummy always-on rows', () => {
    const listener = vi.fn();
    window.addEventListener('settings:navigate-tab', listener);
    try {
      render(<ToolsTab />);
      expect(screen.queryByText('Always on')).not.toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: 'Web Sources' }));
      expect((listener.mock.calls[0][0] as CustomEvent).detail).toEqual({ tab: 'sources' });
    } finally {
      window.removeEventListener('settings:navigate-tab', listener);
    }
  });

  it('shows no custom tools as an empty state', () => {
    withTools([]);
    h.llm.llmSettings = { customTools: undefined };
    render(<ToolsTab />);
    expect(screen.getByText('No custom tools yet.')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Export' })).toBeDisabled();
    expect(screen.queryByLabelText('Test query')).not.toBeInTheDocument();
  });

  describe('starter templates', () => {
    it('describes the chosen template', async () => {
      render(<ToolsTab />);
      expect(screen.getByText('https://openlibrary.org/search.json')).toBeInTheDocument();
      expect(screen.getByText('limit')).toBeInTheDocument();
      await chooseRadixOption(screen.getByLabelText('Preset'), 'Hacker News (Algolia)');
      expect(screen.getByText('https://hn.algolia.com/api/v1/search')).toBeInTheDocument();
      expect(screen.getByText('hitsPerPage')).toBeInTheDocument();
      expect(screen.getByRole('link', { name: 'Open docs' })).toHaveAttribute('href', 'https://hn.algolia.com/api');
    });

    it('adds a starter template as a tool once', async () => {
      render(<ToolsTab />);
      await chooseRadixOption(screen.getByLabelText('Preset'), 'Hacker News (Algolia)');
      fireEvent.click(screen.getByRole('button', { name: 'Add as tool' }));
      expect(screen.getByText('hn_search')).toBeInTheDocument();
      fireEvent.click(screen.getByRole('button', { name: 'Add as tool' }));
      expect(h.toast.info).toHaveBeenCalledWith('"hn_search" is already in your tools');
      expect(screen.getAllByText('hn_search')).toHaveLength(1);
    });

    it('keeps the selected template valid across Radix Select options', () => {
      render(<ToolsTab />);
      expect(screen.getByLabelText('Preset')).toHaveTextContent('Open Library');
      expect(screen.getAllByRole('button', { name: /^Remove / })).toHaveLength(1);
    });
  });

  describe('editing', () => {
    it('adds a blank tool and edits every field', () => {
      withTools([]);
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Add tool' }));
      expect(screen.getByText('Untitled tool')).toBeInTheDocument();
      fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'bird_calls' } });
      fireEvent.change(screen.getByLabelText('Query param'), { target: { value: 'species' } });
      fireEvent.change(screen.getByLabelText('Description'), { target: { value: 'Find bird calls' } });
      fireEvent.change(screen.getByLabelText('Endpoint'), { target: { value: 'https://birds.example.org/api' } });
      fireEvent.change(screen.getByLabelText('Max results param'), { target: { value: 'n' } });
      fireEvent.change(screen.getByLabelText('Default max results'), { target: { value: '12' } });
      fireEvent.change(screen.getByLabelText('Default max results'), { target: { value: '' } });
      expect(screen.getByText('bird_calls')).toBeInTheDocument();
      expect(screen.getByLabelText('Endpoint')).toHaveValue('https://birds.example.org/api');
      expect(screen.getByRole('button', { name: 'Save tools' })).toBeEnabled();
    });

    it('switches a tool off and removes it', () => {
      render(<ToolsTab />);
      const toggle = screen.getByRole('switch', { name: 'Enable tide_tables' });
      expect(toggle).toBeChecked();
      fireEvent.click(toggle);
      expect(screen.getByRole('switch', { name: 'Enable tide_tables' })).not.toBeChecked();
      fireEvent.click(screen.getByRole('button', { name: 'Remove tide_tables' }));
      expect(screen.getByText('No custom tools yet.')).toBeInTheDocument();
    });

    it('labels controls generically for an unnamed tool', () => {
      withTools([{ ...tidesTool, name: '' }]);
      render(<ToolsTab />);
      expect(screen.getByRole('switch', { name: 'Enable this tool' })).toBeInTheDocument();
      expect(screen.getByRole('button', { name: 'Remove this tool' })).toBeInTheDocument();
    });

    it('discards unsaved edits', () => {
      render(<ToolsTab />);
      expect(screen.getByRole('button', { name: 'Discard changes' })).toBeDisabled();
      fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'tides_v2' } });
      fireEvent.click(screen.getByRole('button', { name: 'Discard changes' }));
      expect(screen.getByLabelText('Name')).toHaveValue('tide_tables');
      expect(screen.getByRole('button', { name: 'Save tools' })).toBeDisabled();
    });
  });

  describe('saving', () => {
    it('saves normalized tools and reports it', async () => {
      const pending = deferred<boolean>();
      h.llm.saveLlmUpdates.mockReturnValueOnce(pending.promise);
      render(<ToolsTab />);
      fireEvent.change(screen.getByLabelText('Name'), { target: { value: '  tides_v2  ' } });
      fireEvent.change(screen.getByLabelText('Default max results'), { target: { value: '500' } });
      fireEvent.click(screen.getByRole('button', { name: 'Save tools' }));
      expect(screen.getByRole('button', { name: 'Saving…' })).toBeDisabled();
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
        customTools: [{ ...tidesTool, name: 'tides_v2', defaultMaxResults: 500 }],
      });
      await act(async () => { pending.resolve(true); await pending.promise; });
      expect(h.toast.success).toHaveBeenCalledWith('Tools saved');
      expect(screen.getByLabelText('Name')).toHaveValue('tides_v2');
    });

    it('keeps the draft when the save is refused', async () => {
      h.llm.saveLlmUpdates.mockResolvedValueOnce(false);
      render(<ToolsTab />);
      fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'x ' } });
      fireEvent.click(screen.getByRole('button', { name: 'Save tools' }));
      await waitFor(() => expect(screen.getByRole('button', { name: 'Save tools' })).toBeEnabled());
      expect(h.toast.success).not.toHaveBeenCalled();
      expect(screen.getByLabelText('Name')).toHaveValue('x ');
    });
  });

  describe('testing a tool', () => {
    it('probes the endpoint with the test query and reports the response', async () => {
      const pending = deferred<unknown>();
      h.probe.mockReturnValueOnce(pending.promise);
      render(<ToolsTab />);
      fireEvent.change(screen.getByLabelText('Test query'), { target: { value: '  spring tides  ' } });
      fireEvent.click(screen.getByRole('button', { name: 'Test' }));
      expect(screen.getByRole('button', { name: 'Testing…' })).toBeDisabled();
      expect(h.probe).toHaveBeenCalledWith({
        endpoint: 'https://tides.example.org/search', queryParam: 'q', maxResultsParam: 'limit',
        defaultMaxResults: 5, query: 'spring tides', maxResults: 5,
      }, VaultAPI);
      await act(async () => { pending.resolve({ ok: true, data: { status: 200, finalUrl: 'https://tides.example.org/search?q=spring' } }); await pending.promise; });
      expect(h.toast.success).toHaveBeenCalledWith('Tool responded (HTTP 200)', { message: 'https://tides.example.org/search?q=spring' });
      expect(screen.getByRole('button', { name: 'Test' })).toBeEnabled();
    });

    it('falls back to a default query and reports a failed probe', async () => {
      h.probe.mockResolvedValueOnce({ ok: false, error: 'HTTP 404' });
      render(<ToolsTab />);
      fireEvent.change(screen.getByLabelText('Test query'), { target: { value: '   ' } });
      fireEvent.click(screen.getByRole('button', { name: 'Test' }));
      await waitFor(() => expect(h.toast.error).toHaveBeenCalledWith("The tool didn't respond", { message: 'HTTP 404' }));
      expect(h.probe).toHaveBeenCalledWith(expect.objectContaining({ query: 'test' }), VaultAPI);
    });

    it('needs an endpoint and a query param first', () => {
      withTools([{ ...tidesTool, endpoint: ' ' }, { ...tidesTool, name: 'second', queryParam: '' }]);
      render(<ToolsTab />);
      const tests = screen.getAllByRole('button', { name: 'Test' });
      fireEvent.click(tests[0]);
      expect(h.toast.error).toHaveBeenCalledWith('Add an endpoint first');
      fireEvent.click(tests[1]);
      expect(h.toast.error).toHaveBeenCalledWith('Add a query param first');
      expect(h.probe).not.toHaveBeenCalled();
    });
  });

  describe('import', () => {
    it('imports an array, reading snake_case fields and defaults', async () => {
      h.files.openTextFile.mockResolvedValueOnce({ ok: true, data: JSON.stringify([
        { name: 'star_atlas', endpoint: 'https://stars.example.org', query_param: 'term', max_results_param: 'rows', default_max_results: 7, enabled: false },
        { name: 'plain', endpoint: 'https://plain.example.org' },
        null,
        'not a tool',
      ]) });
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Import' }));
      await waitFor(() => expect(h.toast.success).toHaveBeenCalledWith('Imported 2 tool(s)'));
      expect(h.files.openTextFile).toHaveBeenCalledWith(JSON_FILTERS);
      const names = screen.getAllByLabelText('Name').map((input) => (input as HTMLInputElement).value);
      expect(names).toEqual(['star_atlas', 'plain']);
      expect(screen.getAllByLabelText('Query param').map((input) => (input as HTMLInputElement).value)).toEqual(['term', 'q']);
      expect(screen.getAllByLabelText('Max results param').map((input) => (input as HTMLInputElement).value)).toEqual(['rows', '']);
      expect(screen.getAllByLabelText('Default max results').map((input) => (input as HTMLInputElement).value)).toEqual(['7', '5']);
      expect(screen.getByRole('switch', { name: 'Enable star_atlas' })).not.toBeChecked();
    });

    it('imports an export file with camelCase fields', async () => {
      h.files.openTextFile.mockResolvedValueOnce({ ok: true, data: JSON.stringify({
        version: 1,
        customTools: [{ name: 'herbarium', description: 'Plants', endpoint: 'https://h.example.org', queryParam: 'name', maxResultsParam: 'max', defaultMaxResults: 3, enabled: true }],
      }) });
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Import' }));
      await waitFor(() => expect(h.toast.success).toHaveBeenCalledWith('Imported 1 tool(s)'));
      expect(screen.getByLabelText('Query param')).toHaveValue('name');
      expect(screen.getByLabelText('Description')).toHaveValue('Plants');
    });

    it('does nothing when the picker is cancelled', async () => {
      h.files.openTextFile.mockResolvedValueOnce({ ok: true, data: null });
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Import' }));
      await waitFor(() => expect(h.files.openTextFile).toHaveBeenCalled());
      await waitFor(() => expect(screen.getByRole('button', { name: 'Import' })).toBeEnabled());
      expect(h.toast.success).not.toHaveBeenCalled();
      expect(h.toast.error).not.toHaveBeenCalled();
      expect(screen.getByLabelText('Name')).toHaveValue('tide_tables');
    });

    it('rejects a file of the wrong shape', async () => {
      h.files.openTextFile.mockResolvedValueOnce({ ok: true, data: '{"tools": []}' });
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Import' }));
      await waitFor(() => expect(h.toast.error).toHaveBeenCalledWith("Couldn't read that file", { message: 'Expected an array or { customTools: [...] }' }));
    });

    it('rejects a file with no usable tools', async () => {
      h.files.openTextFile.mockResolvedValueOnce({ ok: true, data: '[1, 2]' });
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Import' }));
      await waitFor(() => expect(h.toast.error).toHaveBeenCalledWith('No valid tools in that file'));
    });

    it('reports unreadable JSON', async () => {
      h.files.openTextFile.mockResolvedValueOnce({ ok: true, data: '{oops' });
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Import' }));
      await waitFor(() => expect(h.toast.error).toHaveBeenCalledWith("Couldn't import tools", expect.objectContaining({ message: expect.stringContaining('SyntaxError') })));
    });

    it('reports a file the backend could not read, with the reason', async () => {
      h.files.openTextFile.mockResolvedValueOnce({
        ok: false,
        error: 'Failed to read file: /tools.json',
        details: { code: 'FILE_READ_ERROR', message: 'Failed to read file: /tools.json', details: 'The file is not valid UTF-8 text.' },
      });
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Import' }));
      await waitFor(() => expect(h.toast.error).toHaveBeenCalledWith("Couldn't import tools", { message: 'Failed to read file: /tools.json: The file is not valid UTF-8 text.' }));
      expect(screen.getByLabelText('Name')).toHaveValue('tide_tables');
    });

    it('shows progress while importing', async () => {
      const picked = deferred<unknown>();
      h.files.openTextFile.mockReturnValueOnce(picked.promise);
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Import' }));
      expect(screen.getByRole('button', { name: 'Importing…' })).toBeDisabled();
      expect(h.files.openTextFile).toHaveBeenCalledTimes(1);
      await act(async () => { picked.resolve({ ok: true, data: null }); await picked.promise; });
      expect(screen.getByRole('button', { name: 'Import' })).toBeEnabled();
    });
  });

  describe('export', () => {
    it('writes the tools to the chosen file', async () => {
      h.files.saveTextFile.mockResolvedValueOnce({ ok: true, data: true });
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Export' }));
      await waitFor(() => expect(h.toast.success).toHaveBeenCalledWith('Tools exported'));
      expect(h.files.saveTextFile).toHaveBeenCalledWith(
        'lattice-custom-tools.json',
        JSON_FILTERS,
        JSON.stringify({ version: 1, customTools: [tidesTool] }, null, 2),
      );
    });

    it('does nothing when the save dialog is cancelled', async () => {
      h.files.saveTextFile.mockResolvedValueOnce({ ok: true, data: false });
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Export' }));
      await waitFor(() => expect(h.files.saveTextFile).toHaveBeenCalled());
      await waitFor(() => expect(screen.getByRole('button', { name: 'Export' })).toBeEnabled());
      expect(h.toast.success).not.toHaveBeenCalled();
      expect(h.toast.error).not.toHaveBeenCalled();
    });

    it('reports a failed write', async () => {
      h.files.saveTextFile.mockResolvedValueOnce({ ok: false, error: 'permission denied' });
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Export' }));
      await waitFor(() => expect(h.toast.error).toHaveBeenCalledWith("Couldn't export tools", { message: 'permission denied' }));
    });

    it('shows progress while exporting', async () => {
      const picked = deferred<unknown>();
      h.files.saveTextFile.mockReturnValueOnce(picked.promise);
      render(<ToolsTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Export' }));
      expect(screen.getByRole('button', { name: 'Exporting…' })).toBeDisabled();
      expect(h.files.saveTextFile).toHaveBeenCalledTimes(1);
      await act(async () => { picked.resolve({ ok: true, data: false }); await picked.promise; });
      expect(screen.getByRole('button', { name: 'Export' })).toBeEnabled();
    });
  });
});
