import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type { LocalAiDiagnostics } from '@/lib/bindings';

import { LocalAiDiagnosticsPanel } from './LocalAiDiagnosticsPanel';

const mockGetLocalAiDiagnostics = vi.hoisted(() => vi.fn());
const mockReconnectLocalAi = vi.hoisted(() => vi.fn());
const mockToast = vi.hoisted(() => ({
  success: vi.fn(),
  info: vi.fn(),
  error: vi.fn(),
}));

vi.mock('@/lib/api', () => {
  const mockApi = {
    getLocalAiDiagnostics: mockGetLocalAiDiagnostics,
    reconnectLocalAi: mockReconnectLocalAi,
  };
  return {
    __esModule: true,
    VaultAPI: mockApi,
    default: mockApi,
  };
});

vi.mock('@/stores/toastStore', () => ({
  toast: mockToast,
}));

const HEALTHY_REPORT: LocalAiDiagnostics = {
  overallStatus: 'healthy',
  checkedAt: '2026-12-13T07:20:00Z',
  hardware: {
    platform: 'macOS',
    cpuArchitecture: 'aarch64',
    cpuModel: 'Apple M3 Pro',
    cpuCores: 12,
    appleSilicon: true,
    totalRamGb: 36,
    availableRamGb: 24,
    accelerationBackend: 'Metal',
    gpuName: 'Apple M3 Pro',
    gpuVramGb: 27,
    unifiedMemory: true,
    recommendedQuantizationTier: 'Q6_K / Q4_K_M (High quality)',
    recommendedQuantizationDetail: '27 GB unified memory fits 8B–24B models cleanly at Q4_K_M.',
  },
  sidecar: {
    status: 'ok',
    binaryName: 'llama-server',
    resolvedPath: '/Applications/Lattice.app/Contents/MacOS/llama-server',
    exists: true,
    executable: true,
    version: 'version: 9000',
    summary: 'Ready (version: 9000)',
    actionableFix: null,
  },
  chatModel: {
    status: 'ok',
    provider: 'local',
    modelName: 'Qwen3 8B',
    modelId: 'qwen3-8b-q4_k_m',
    endpoint: 'bundled llama-server',
    reachable: true,
    loaded: true,
    availableModels: [],
    summary: 'Loaded and ready on bundled llama-server (32768 tokens context).',
    actionableFix: null,
  },
  embeddingModel: {
    status: 'ok',
    modelName: 'Qwen3 Embedding 0.6B',
    modelId: 'qwen3-embedding-0.6b',
    loaded: true,
    modelDimension: 1024,
    summary: 'Loaded and ready (1024 dimensions).',
    actionableFix: null,
  },
  vectorIndex: {
    status: 'ok',
    boundIdentity: 'sha256:embed-v1',
    indexDimension: 1024,
    modelDimension: 1024,
    dimensionCompatible: true,
    indexedVectors: 42,
    totalChunks: 42,
    compression: 'Full (f32)',
    summary: 'Ready (1024d, Full (f32)) · 42 indexed vector(s) across 42 chunk(s).',
    actionableFix: null,
  },
  loadedRuntimeModels: [
    {
      name: 'Qwen3 8B',
      provider: 'local-sidecar',
      contextTokens: 32768,
      inFlight: 0,
      degraded: null,
    },
  ],
};

const ACTION_REQUIRED_REPORT: LocalAiDiagnostics = {
  ...HEALTHY_REPORT,
  overallStatus: 'action_required',
  sidecar: {
    status: 'error',
    binaryName: 'llama-server',
    resolvedPath: '/opt/lattice/llama-server',
    exists: false,
    executable: false,
    version: null,
    summary: 'Bundled llama-server sidecar binary is missing',
    actionableFix: 'Reinstall Lattice to restore the local inference engine.',
  },
  chatModel: {
    status: 'error',
    provider: 'llamacpp',
    modelName: 'qwen3-14b',
    modelId: 'qwen3-14b',
    endpoint: 'http://localhost:8080',
    reachable: false,
    loaded: false,
    availableModels: [],
    summary: 'Cannot reach llama.cpp server at http://localhost:8080 (connection refused or host unreachable).',
    actionableFix: 'Start your llama.cpp server or verify the URL in Settings → Chat, then click Reconnect & Reload.',
  },
  vectorIndex: {
    status: 'error',
    boundIdentity: 'sha256:old',
    indexDimension: 384,
    modelDimension: 1024,
    dimensionCompatible: false,
    indexedVectors: 10,
    totalChunks: 42,
    compression: 'Full (f32)',
    summary: 'Vector index dimension (384d) does not match active embedding model (1024d).',
    actionableFix: 'Click Reconnect & Reload to hot-rebind the vector index to the active embedding model without restarting.',
  },
  loadedRuntimeModels: [],
};

function renderPanel() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <LocalAiDiagnosticsPanel />
    </QueryClientProvider>,
  );
}

describe('LocalAiDiagnosticsPanel', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockGetLocalAiDiagnostics.mockResolvedValue({ ok: true, data: HEALTHY_REPORT });
    mockReconnectLocalAi.mockResolvedValue({ ok: true, data: HEALTHY_REPORT });
  });

  it('renders hardware, quantization tier, sidecar, chat, embedding, and vector index health', async () => {
    renderPanel();

    expect(await screen.findByText('Healthy')).toBeInTheDocument();
    expect(screen.getByText(/Apple Silicon/)).toBeInTheDocument();
    expect(screen.getByText('Metal')).toBeInTheDocument();
    expect(screen.getByText('Q6_K / Q4_K_M (High quality)')).toBeInTheDocument();
    expect(screen.getByText('Present · Executable')).toBeInTheDocument();
    expect(screen.getByText('/Applications/Lattice.app/Contents/MacOS/llama-server')).toBeInTheDocument();
    expect(screen.getByText('Loaded in memory')).toBeInTheDocument();
    expect(screen.getByText('Compatible')).toBeInTheDocument();
    expect(screen.getByText(/42 \/ 42 chunks/)).toBeInTheDocument();
    expect(screen.getByText(/Loaded Runtime Instances \(1\)/)).toBeInTheDocument();
  });

  it('surfaces missing sidecar, unreachable server, and dimension mismatch with actionable fixes', async () => {
    mockGetLocalAiDiagnostics.mockResolvedValueOnce({ ok: true, data: ACTION_REQUIRED_REPORT });
    renderPanel();

    expect(await screen.findByText('Action required')).toBeInTheDocument();
    expect(screen.getByText('Bundled llama-server sidecar binary is missing')).toBeInTheDocument();
    expect(screen.getByText(/Reinstall Lattice to restore/)).toBeInTheDocument();
    expect(screen.getByText(/Cannot reach llama.cpp server at http:\/\/localhost:8080/)).toBeInTheDocument();
    expect(screen.getByText('Mismatch')).toBeInTheDocument();
    expect(screen.getByText(/hot-rebind the vector index/)).toBeInTheDocument();
    expect(document.body).not.toHaveTextContent(/model does not exist/i);
  });

  it('re-checks diagnostics and performs 1-click zero-restart Reconnect & Reload', async () => {
    mockGetLocalAiDiagnostics
      .mockResolvedValueOnce({ ok: true, data: ACTION_REQUIRED_REPORT })
      .mockResolvedValueOnce({ ok: true, data: ACTION_REQUIRED_REPORT });
    mockReconnectLocalAi.mockResolvedValueOnce({ ok: true, data: HEALTHY_REPORT });

    renderPanel();
    expect(await screen.findByText('Action required')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Re-check' }));
    await waitFor(() => expect(mockGetLocalAiDiagnostics).toHaveBeenCalledTimes(2));

    fireEvent.click(screen.getByRole('button', { name: 'Reconnect & Reload' }));
    await waitFor(() => expect(mockReconnectLocalAi).toHaveBeenCalledTimes(1));
    expect(await screen.findByText('Healthy')).toBeInTheDocument();
    expect(mockToast.success).toHaveBeenCalledWith('Local AI reconnected and ready');
  });

  it('reports diagnostic fetch errors clearly', async () => {
    mockGetLocalAiDiagnostics.mockResolvedValueOnce({ ok: false, error: 'IPC unavailable' });
    renderPanel();

    expect(await screen.findByText(/Could not run Local AI diagnostics: IPC unavailable/)).toBeInTheDocument();
  });
});
