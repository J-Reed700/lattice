import { useCallback, useState } from 'react';

import {
  type QueryClient,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type {
  HubAuditPageDto,
  HubAuditQueryDto,
  HubCreateClientRequestDto,
  HubGrantDto,
  HubPullSyncStatusDto,
  HubSaveHostConfigRequestDto,
  HubSaveSpokeConfigRequestDto,
  HubSpokeStatusDto,
} from '@/lib/bindings';
import { HUB_PROPOSALS_REFETCH_MS } from '@/shared/memory/proposalPolling';

export const hubKeys = {
  all: ['hub'] as const,
  pendingCount: () => ['hubProposals', 'pendingCount'] as const,
  clients: () => ['hub', 'clients'] as const,
  vaults: () => ['hub', 'vaults'] as const,
  host: () => ['hub', 'host'] as const,
  spoke: () => ['hub', 'spoke'] as const,
  staging: () => ['hub', 'staging'] as const,
  audit: (filter: Omit<HubAuditQueryDto, 'cursor'>) => ['hub', 'audit', filter] as const,
  accessPreview: (grant: HubGrantDto) => ['hub', 'accessPreview', grant] as const,
  memoryAccess: (memoryId: string | null) => ['hub', 'memoryAccess', memoryId] as const,
  documentProvenance: (documentId: string | null) =>
    ['hub', 'documentProvenance', documentId] as const,
};

/** What a pull sync can add or change on this device. */
const PULLED_CONTENT_KEYS = [
  ['memory'],
  ['hubProposals'],
  ['hub', 'vaults'],
  ['hub', 'memoryAccess'],
  ['hub', 'documentProvenance'],
  ['conversationKnowledge'],
  ['conversationMemory'],
  ['library-documents'],
  ['spaces'],
  ['corpus'],
  ['dashboard'],
  ['search'],
] as const;

/** A short pass can finish between two refreshes, so a new completion time counts too. */
function pullSyncEnded(previous: HubPullSyncStatusDto, next: HubPullSyncStatusDto): boolean {
  const stoppedRunning = previous.state === 'running' && next.state !== 'running';
  const completedSince = next.completedAt !== null && next.completedAt !== previous.completedAt;
  return stoppedRunning || completedSince;
}

function refreshPulledContent(queryClient: QueryClient) {
  for (const queryKey of PULLED_CONTENT_KEYS) {
    void queryClient.invalidateQueries({ queryKey });
  }
}

export function useHubPendingProposalCountQuery(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: hubKeys.pendingCount(),
    enabled,
    staleTime: 15_000,
    // As live as the list it counts. It stops with the last view that shows it.
    refetchInterval: HUB_PROPOSALS_REFETCH_MS,
    queryFn: async () => {
      const fn = api.hubPendingProposalCount;
      if (typeof fn !== 'function') return 0;
      const res = await fn();
      // Throwing keeps the last known count on screen instead of showing none.
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
  });
}

export function useHubClientsQuery(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: hubKeys.clients(),
    enabled,
    queryFn: async () => {
      const fn = api.hubListClients;
      if (typeof fn !== 'function') return [];
      const res = await fn();
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
  });
}

export function useHubVaultsQuery(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: hubKeys.vaults(),
    enabled,
    queryFn: async () => {
      const fn = api.hubListVaults;
      if (typeof fn !== 'function') {
        return { defaultVaultSensitivity: 'personal', vaults: [] };
      }
      const res = await fn();
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
  });
}

export function useHubHostStatusQuery(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: hubKeys.host(),
    enabled,
    queryFn: async () => {
      const fn = api.hubGetHostStatus;
      if (typeof fn !== 'function') return null;
      const res = await fn();
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
  });
}

export function useHubSpokeStatusQuery(enabled = true) {
  const api = useApi();
  const queryClient = useQueryClient();
  return useQuery({
    queryKey: hubKeys.spoke(),
    enabled,
    refetchInterval: (query) => (query.state.data?.pullSync.state === 'running' ? 2000 : false),
    queryFn: async () => {
      const fn = api.hubGetSpokeStatus;
      if (typeof fn !== 'function') return null;
      const res = await fn();
      if (!res.ok) throw new Error(res.error);
      // Checked here, not in a component, so every page watching the status gets it once.
      const previous = queryClient.getQueryData<HubSpokeStatusDto | null>(hubKeys.spoke());
      if (previous && pullSyncEnded(previous.pullSync, res.data.pullSync)) {
        refreshPulledContent(queryClient);
      }
      return res.data;
    },
  });
}

export function useHubAccessPreviewQuery(grant: HubGrantDto | null) {
  const api = useApi();
  return useQuery({
    queryKey: grant ? hubKeys.accessPreview(grant) : ['hub', 'accessPreview', 'none'],
    enabled: grant !== null,
    queryFn: async () => {
      if (!grant) throw new Error('Grant required');
      const fn = api.hubPreviewClientAccess;
      if (typeof fn !== 'function') throw new Error('Preview unavailable');
      const res = await fn(grant);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
  });
}

export function useHubMemoryAccessQuery(memoryId: string | null) {
  const api = useApi();
  return useQuery({
    queryKey: hubKeys.memoryAccess(memoryId),
    enabled: memoryId !== null,
    queryFn: async () => {
      if (!memoryId) return [];
      const fn = api.hubPreviewMemoryAccess;
      if (typeof fn !== 'function') return [];
      const res = await fn(memoryId);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
  });
}

export function useHubAuditInfiniteQuery(
  filter: Omit<HubAuditQueryDto, 'cursor'>,
  enabled = true,
) {
  const api = useApi();
  return useInfiniteQuery({
    queryKey: hubKeys.audit(filter),
    enabled,
    // Other apps add entries, and nothing here is told when they do.
    staleTime: 0,
    initialPageParam: null as string | null,
    queryFn: async ({ pageParam }): Promise<HubAuditPageDto> => {
      const fn = api.hubListAuditEntries;
      if (typeof fn !== 'function') return { entries: [], nextCursor: null };
      const res = await fn({ ...filter, cursor: pageParam });
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
  });
}

export function useHubStagingStatusQuery(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: hubKeys.staging(),
    enabled,
    queryFn: async () => {
      const fn = api.hubGetStagingStatus;
      if (typeof fn !== 'function') return { blobCount: 0, totalBytes: 0, oldestUploadedAt: null };
      const res = await fn();
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
  });
}

export function useHubDocumentProvenanceQuery(documentId: string | null) {
  const api = useApi();
  return useQuery({
    queryKey: hubKeys.documentProvenance(documentId),
    enabled: documentId !== null,
    queryFn: async () => {
      if (!documentId) return null;
      const fn = api.hubGetDocumentProvenance;
      if (typeof fn !== 'function') return null;
      const res = await fn(documentId);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
  });
}

export function useHubControlMutations() {
  const api = useApi();
  const queryClient = useQueryClient();

  // Secret-bearing actions (client token creation/rotation, spoke token save &
  // connection probe) run imperatively instead of via `useMutation` so plaintext
  // bearer tokens are NEVER retained in TanStack Query's `MutationCache`.
  const [isCreatingClient, setIsCreatingClient] = useState(false);
  const [isRotatingToken, setIsRotatingToken] = useState(false);
  const [isSavingSpoke, setIsSavingSpoke] = useState(false);
  const [isTestingConnection, setIsTestingConnection] = useState(false);

  const createClientMutateAsync = useCallback(
    async (request: HubCreateClientRequestDto) => {
      const fn = api.hubCreateClient;
      if (typeof fn !== 'function') throw new Error('Client creation unavailable');
      setIsCreatingClient(true);
      try {
        const res = await fn(request);
        if (!res.ok) throw new Error(res.error);
        await queryClient.invalidateQueries({ queryKey: hubKeys.clients() });
        await queryClient.invalidateQueries({ queryKey: ['hub', 'memoryAccess'] });
        return res.data;
      } finally {
        setIsCreatingClient(false);
      }
    },
    [api, queryClient],
  );

  const updateClientGrant = useMutation({
    mutationFn: async ({ clientId, grant }: { clientId: string; grant: HubGrantDto }) => {
      const fn = api.hubUpdateClientGrant;
      if (typeof fn !== 'function') throw new Error('Grant update unavailable');
      const res = await fn(clientId, grant);
      if (!res.ok) throw new Error(res.error);
    },
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: hubKeys.clients() });
      await queryClient.invalidateQueries({ queryKey: ['hub', 'memoryAccess'] });
    },
  });

  const rotateClientTokenMutateAsync = useCallback(
    async (clientId: string) => {
      const fn = api.hubRotateClientToken;
      if (typeof fn !== 'function') throw new Error('Token rotation unavailable');
      setIsRotatingToken(true);
      try {
        const res = await fn(clientId);
        if (!res.ok) throw new Error(res.error);
        await queryClient.invalidateQueries({ queryKey: hubKeys.clients() });
        return res.data;
      } finally {
        setIsRotatingToken(false);
      }
    },
    [api, queryClient],
  );

  const createClient = { isPending: isCreatingClient, mutateAsync: createClientMutateAsync };
  const rotateClientToken = { isPending: isRotatingToken, mutateAsync: rotateClientTokenMutateAsync };

  const revokeClient = useMutation({
    mutationFn: async (clientId: string) => {
      const fn = api.hubRevokeClient;
      if (typeof fn !== 'function') throw new Error('Client revocation unavailable');
      const res = await fn(clientId);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: hubKeys.clients() });
      await queryClient.invalidateQueries({ queryKey: ['hub', 'memoryAccess'] });
    },
  });

  const setSpaceSensitivity = useMutation({
    mutationFn: async ({
      spaceId,
      sensitivity,
      confirmedGainingClientIds,
    }: {
      spaceId: string;
      sensitivity: string;
      confirmedGainingClientIds: string[];
    }) => {
      const fn = api.hubSetSpaceSensitivity;
      if (typeof fn !== 'function') throw new Error('Sensitivity update unavailable');
      const res = await fn(spaceId, sensitivity, confirmedGainingClientIds);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    // A refusal means who can read has changed, so it refreshes too.
    onSettled: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: hubKeys.vaults() }),
        queryClient.invalidateQueries({ queryKey: ['hub', 'accessPreview'] }),
        queryClient.invalidateQueries({ queryKey: ['hub', 'memoryAccess'] }),
        queryClient.invalidateQueries({ queryKey: ['memory'] }),
      ]);
    },
  });

  const setDefaultSensitivity = useMutation({
    mutationFn: async (sensitivity: string) => {
      const fn = api.hubSetDefaultVaultSensitivity;
      if (typeof fn !== 'function') throw new Error('Default sensitivity update unavailable');
      const res = await fn(sensitivity);
      if (!res.ok) throw new Error(res.error);
    },
    // The level is saved even when the server then fails to restart with it.
    onSettled: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: hubKeys.vaults() }),
        queryClient.invalidateQueries({ queryKey: hubKeys.host() }),
        queryClient.invalidateQueries({ queryKey: ['hub', 'accessPreview'] }),
        queryClient.invalidateQueries({ queryKey: ['hub', 'memoryAccess'] }),
        queryClient.invalidateQueries({ queryKey: ['memory'] }),
      ]);
    },
  });

  const setUplinkSpace = useMutation({
    mutationFn: async ({ spaceId, enabled }: { spaceId: string; enabled: boolean }) => {
      const fn = api.hubSetUplinkSpace;
      if (typeof fn !== 'function') throw new Error('Auto-push toggle unavailable');
      const res = await fn(spaceId, enabled);
      if (!res.ok) throw new Error(res.error);
    },
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: hubKeys.vaults() });
    },
  });

  const saveHostConfig = useMutation({
    mutationFn: async (request: HubSaveHostConfigRequestDto) => {
      const fn = api.hubSaveHostConfig;
      if (typeof fn !== 'function') throw new Error('Host configuration unavailable');
      const res = await fn(request);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    // Failures refresh too: a failed restart must not keep showing "Running".
    onSettled: async () => {
      await queryClient.invalidateQueries({ queryKey: hubKeys.host() });
      await queryClient.invalidateQueries({ queryKey: hubKeys.vaults() });
    },
  });

  const startHost = useMutation({
    mutationFn: async () => {
      const fn = api.hubStartHost;
      if (typeof fn !== 'function') throw new Error('In-app host unavailable');
      const res = await fn();
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    onSettled: async () => {
      await queryClient.invalidateQueries({ queryKey: hubKeys.host() });
    },
  });

  const stopHost = useMutation({
    mutationFn: async () => {
      const fn = api.hubStopHost;
      if (typeof fn !== 'function') throw new Error('In-app host unavailable');
      const res = await fn();
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    onSettled: async () => {
      await queryClient.invalidateQueries({ queryKey: hubKeys.host() });
    },
  });

  const saveSpokeConfigMutateAsync = useCallback(
    async (request: HubSaveSpokeConfigRequestDto) => {
      const fn = api.hubSaveSpokeConfig;
      if (typeof fn !== 'function') throw new Error('Spoke settings unavailable');
      setIsSavingSpoke(true);
      try {
        const res = await fn(request);
        if (!res.ok) throw new Error(res.error);
        return res.data;
      } finally {
        // The host too: saving the Spoke role turns the in-app server off.
        await Promise.all([
          queryClient.invalidateQueries({ queryKey: hubKeys.spoke() }),
          queryClient.invalidateQueries({ queryKey: hubKeys.host() }),
        ]);
        setIsSavingSpoke(false);
      }
    },
    [api, queryClient],
  );

  const testConnectionMutateAsync = useCallback(
    async ({ hubUrl, token }: { hubUrl?: string | null; token?: string | null }) => {
      const fn = api.hubTestHubConnection;
      if (typeof fn !== 'function') throw new Error('Connection test unavailable');
      setIsTestingConnection(true);
      try {
        const res = await fn(hubUrl, token);
        if (!res.ok) throw new Error(res.error);
        return res.data;
      } finally {
        setIsTestingConnection(false);
      }
    },
    [api],
  );

  const saveSpokeConfig = { isPending: isSavingSpoke, mutateAsync: saveSpokeConfigMutateAsync };
  const testConnection = { isPending: isTestingConnection, mutateAsync: testConnectionMutateAsync };

  const startPullSync = useMutation({
    mutationFn: async (disconnect: boolean) => {
      const fn = api.hubStartPullSync;
      if (typeof fn !== 'function') throw new Error('Pull sync unavailable');
      const res = await fn(disconnect);
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: hubKeys.spoke() });
    },
  });

  const sweepStagedBlobs = useMutation({
    mutationFn: async () => {
      const fn = api.hubSweepStagedBlobs;
      if (typeof fn !== 'function') throw new Error('Staging cleanup unavailable');
      const res = await fn();
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    onSuccess: async () => {
      await queryClient.invalidateQueries({ queryKey: hubKeys.staging() });
    },
  });

  const acceptOwnerProposals = useMutation({
    mutationFn: async () => {
      const fn = api.hubAcceptOwnerProposals;
      if (typeof fn !== 'function') throw new Error('Bulk proposal accept unavailable');
      const res = await fn();
      if (!res.ok) throw new Error(res.error);
      return res.data;
    },
    // Refreshed after a failure too: some proposals may already be accepted.
    onSettled: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ['hubProposals'] }),
        queryClient.invalidateQueries({ queryKey: ['memory'] }),
        queryClient.invalidateQueries({ queryKey: ['conversationMemory'] }),
        queryClient.invalidateQueries({ queryKey: ['conversationKnowledge'] }),
        queryClient.invalidateQueries({ queryKey: hubKeys.vaults() }),
        queryClient.invalidateQueries({ queryKey: ['hub', 'memoryAccess'] }),
      ]);
    },
  });

  return {
    createClient,
    updateClientGrant,
    rotateClientToken,
    revokeClient,
    setSpaceSensitivity,
    setDefaultSensitivity,
    setUplinkSpace,
    saveHostConfig,
    startHost,
    stopHost,
    saveSpokeConfig,
    testConnection,
    startPullSync,
    sweepStagedBlobs,
    acceptOwnerProposals,
  };
}
