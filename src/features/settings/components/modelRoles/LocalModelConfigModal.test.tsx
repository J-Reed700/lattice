import { useState } from 'react';

import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { makeAppSettings } from '@/tests/fixtures/appSettings';
import type { DownloadedModel } from '@/types/downloadedModels';

import { LocalModelConfigModal } from './LocalModelConfigModal';

const mockUpdateSettings = vi.fn().mockResolvedValue({ ok: true });
let mockSettings = makeAppSettings();

vi.mock('@/shared/settings/useSettingsQuery', () => ({
  useSettingsQuery: () => ({ data: mockSettings }),
  useUpdateSettingsMutation: () => ({
    mutateAsync: (...args: unknown[]) => mockUpdateSettings(...args),
    isPending: false,
  }),
}));

// The dialog's role toggles read the roles context; the role logic itself
// is covered by RoleButton's and ModelRolesContext's own tests.
vi.mock('./ModelRolesContext', () => ({
  useModelRoles: () => ({
    assignRole: vi.fn(),
    chatProvider: mockSettings.llm.provider,
    llmSettings: mockSettings.llm,
  }),
}));

function sampleModel(overrides: Partial<DownloadedModel> = {}): DownloadedModel {
  return {
    id: 'm1',
    model_name: 'Qwen2.5-Coder-7B-Instruct-Q4_K_M.gguf',
    model_id: 'qwen2.5-coder-7b',
    file_path: '/models/Qwen2.5-Coder-7B-Instruct-Q4_K_M.gguf',
    file_size_bytes: 4_680_000_000,
    model_type: 'chat',
    downloaded_at: '2026-09-01T00:00:00Z',
    last_used_at: null,
    use_count: 0,
    is_active_for_chat: true,
    is_active_for_embedding: false,
    is_active_for_utility: false,
    backend: 'local',
    trained_context_length: 32768,
    ...overrides,
  };
}

describe('LocalModelConfigModal', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    mockSettings = makeAppSettings();
    mockUpdateSettings.mockReset().mockResolvedValue({ ok: true });
  });

  it('renders model info and the maximum context', () => {
    render(
      <TooltipProvider>
        <LocalModelConfigModal
          isOpen
          onClose={vi.fn()}
          model={sampleModel()}
        />
      </TooltipProvider>,
    );

    expect(
      screen.getByRole('heading', { name: 'Qwen2.5-Coder-7B-Instruct-Q4_K_M.gguf' }),
    ).toBeInTheDocument();
    expect(screen.getByText('Max')).toBeInTheDocument();
    expect(screen.getByText((32768).toLocaleString())).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Auto' })).not.toBeInTheDocument();
    expect(screen.getByText('Q4_K_M')).toBeInTheDocument();
  });

  it('renders interactive tooltip triggers with accessible descriptions for all 4 settings', () => {
    render(
      <TooltipProvider>
        <LocalModelConfigModal
          isOpen
          onClose={vi.fn()}
          model={sampleModel()}
        />
      </TooltipProvider>,
    );

    const helpButtons = screen.getAllByRole('button', { name: /^More information:/ });
    expect(helpButtons).toHaveLength(4);

    expect(helpButtons[0]).toHaveAttribute(
      'title',
      expect.stringContaining('Tokens the model keeps in its active context window'),
    );
    expect(helpButtons[1]).toHaveAttribute(
      'title',
      expect.stringContaining('Parallel slots (-np)'),
    );
    expect(helpButtons[2]).toHaveAttribute(
      'title',
      expect.stringContaining('Fix the random number generator seed'),
    );
    expect(helpButtons[3]).toHaveAttribute(
      'title',
      expect.stringContaining('Quantize the K and V caches to q8_0'),
    );
  });

  it('starts at the model maximum and leaves an untouched window unsaved', async () => {
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <LocalModelConfigModal isOpen onClose={vi.fn()} model={sampleModel()} />
      </TooltipProvider>,
    );

    expect(screen.getByRole('spinbutton', { name: 'Context Length' })).toHaveValue(32768);
    await user.click(screen.getByRole('button', { name: 'Save' }));

    expect(mockUpdateSettings).toHaveBeenCalledWith({
      category: 'llm',
      updates: expect.objectContaining({
        localModelConfigs: expect.objectContaining({
          'qwen2.5-coder-7b': expect.objectContaining({ contextLength: null }),
        }),
      }),
    });
  });

  it('with no window saved shows the largest window that fits, keeps the maximum visible, and saves nothing for it', async () => {
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <LocalModelConfigModal
          isOpen
          onClose={vi.fn()}
          model={sampleModel({
            fits_context_length: 20_480,
            fits_context_length_with_kv_quantization: 40_960,
          })}
        />
      </TooltipProvider>,
    );

    expect(screen.getByRole('spinbutton', { name: 'Context Length' })).toHaveValue(20480);
    expect(
      screen.getByText(
        "Loads at 20,480 tokens, the largest window that fits this machine's memory now. The model was trained for up to 32,768.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByText((32768).toLocaleString())).toBeInTheDocument();
    expect(screen.queryByText(/May not fit/)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(mockUpdateSettings).toHaveBeenCalledWith({
      category: 'llm',
      updates: expect.objectContaining({
        localModelConfigs: expect.objectContaining({
          'qwen2.5-coder-7b': expect.objectContaining({ contextLength: null }),
        }),
      }),
    });
  });

  it('says the model may not fit at any window when not even its weights fit', () => {
    render(
      <TooltipProvider>
        <LocalModelConfigModal
          isOpen
          onClose={vi.fn()}
          model={sampleModel({ fits_context_length: 0 })}
        />
      </TooltipProvider>,
    );

    expect(screen.getByRole('spinbutton', { name: 'Context Length' })).toHaveValue(32768);
    expect(
      screen.getByText("This model may not fit in this machine's memory at any context window."),
    ).toBeInTheDocument();
    expect(screen.queryByText(/Loads at/)).not.toBeInTheDocument();
  });

  it('follows the KV cache setting while no window is saved', async () => {
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <LocalModelConfigModal
          isOpen
          onClose={vi.fn()}
          model={sampleModel({
            fits_context_length: 20_480,
            fits_context_length_with_kv_quantization: 40_960,
          })}
        />
      </TooltipProvider>,
    );

    // A q8_0 cache fits the whole trained window.
    await user.click(screen.getByRole('switch', { name: 'KV Cache Quantization' }));
    expect(screen.getByRole('spinbutton', { name: 'Context Length' })).toHaveValue(32768);
    expect(screen.queryByText(/Loads at/)).not.toBeInTheDocument();
  });

  it('warns when a saved window may not fit, and never changes it', async () => {
    const user = userEvent.setup();
    mockSettings = makeAppSettings();
    mockSettings.llm.localModelConfigs = {
      'qwen2.5-coder-7b': { contextLength: 32768 },
    };
    render(
      <TooltipProvider>
        <LocalModelConfigModal
          isOpen
          onClose={vi.fn()}
          model={sampleModel({
            fits_context_length: 20_480,
            fits_context_length_with_kv_quantization: 40_960,
          })}
        />
      </TooltipProvider>,
    );

    expect(
      screen.getByText("May not fit in this machine's memory — about 20,480 tokens fit"),
    ).toBeInTheDocument();
    expect(screen.getByRole('spinbutton', { name: 'Context Length' })).toHaveValue(32768);
    expect(screen.queryByText(/Loads at/)).not.toBeInTheDocument();

    // A q8_0 cache fits the whole window.
    await user.click(screen.getByRole('switch', { name: 'KV Cache Quantization' }));
    expect(screen.queryByText(/May not fit/)).not.toBeInTheDocument();
  });

  it('saves settings with localModelConfigs payload when Save is clicked', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();

    render(
      <TooltipProvider>
        <LocalModelConfigModal
          isOpen
          onClose={onClose}
          model={sampleModel()}
        />
      </TooltipProvider>,
    );

    // Set a context length of the user's own
    fireEvent.change(screen.getByRole('spinbutton', { name: 'Context Length' }), {
      target: { value: '8192' },
    });

    // Toggle KV cache quantization switch
    const kvSwitch = screen.getByRole('switch', { name: 'KV Cache Quantization' });
    await user.click(kvSwitch);

    // Click Save
    const saveButton = screen.getByRole('button', { name: 'Save' });
    await user.click(saveButton);

    expect(mockUpdateSettings).toHaveBeenCalledWith({
      category: 'llm',
      updates: expect.objectContaining({
        localModelConfigs: expect.objectContaining({
          'qwen2.5-coder-7b': expect.objectContaining({
            contextLength: 8192,
            kvCacheQuantization: true,
            seed: null,
          }),
        }),
      }),
    });
    expect(onClose).toHaveBeenCalled();
  });

  it('triggers onLoadModel when Load Model is clicked', async () => {
    const user = userEvent.setup();
    const onLoadModel = vi.fn().mockResolvedValue(undefined);
    const onClose = vi.fn();

    render(
      <TooltipProvider>
        <LocalModelConfigModal
          isOpen
          onClose={onClose}
          model={sampleModel()}
          onLoadModel={onLoadModel}
        />
      </TooltipProvider>,
    );

    const loadButton = screen.getByRole('button', { name: 'Load Model' });
    await user.click(loadButton);

    expect(mockUpdateSettings).toHaveBeenCalled();
    expect(onClose).toHaveBeenCalled();
    expect(onLoadModel).toHaveBeenCalled();
  });

  it('keeps the vision switch, which the model row owns, when it saves', async () => {
    const user = userEvent.setup();
    mockSettings.llm.localModelConfigs = { 'qwen2.5-coder-7b': { contextLength: null, vision: false } };

    render(
      <TooltipProvider>
        <LocalModelConfigModal isOpen onClose={vi.fn()} model={sampleModel()} />
      </TooltipProvider>,
    );
    await user.click(screen.getByRole('button', { name: 'Save' }));

    expect(mockUpdateSettings).toHaveBeenCalledWith({
      category: 'llm',
      updates: expect.objectContaining({
        localModelConfigs: { 'qwen2.5-coder-7b': expect.objectContaining({ vision: false }) },
      }),
    });
    mockSettings = makeAppSettings();
  });

  it('constrains height with a scrollable body and restores focus to the opener on close', async () => {
    const user = userEvent.setup();
    function Harness() {
      const [open, setOpen] = useState(false);
      return (
        <TooltipProvider>
          <button type="button" onClick={() => setOpen(true)}>
            Configure model
          </button>
          <LocalModelConfigModal
            isOpen={open}
            onClose={() => setOpen(false)}
            model={sampleModel()}
          />
        </TooltipProvider>
      );
    }

    render(<Harness />);
    const opener = screen.getByRole('button', { name: 'Configure model' });
    opener.focus();
    await user.click(opener);

    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveClass('flex', 'flex-col', 'max-h-[85vh]');
    expect(dialog.querySelector('.overflow-y-auto')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(document.activeElement).toBe(opener);
  });
});
