import { useEffect, useRef, useState } from "react";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Check,
  ChevronDown,
  Code2,
  ExternalLink,
  LoaderCircle,
  RefreshCw,
  ShieldCheck,
} from "lucide-react";

import { useApi } from '@/contexts/ApiContext';
import { LEARNING_RUNTIME_CATALOG_KEY, learningPracticalWorkspaceKey as workspaceKey } from "@/features/learning/api/learningQueryKeys";
import { newId, unwrap } from '@/lib/api';
import type {
  LearningContainerEngine,
  LearningBuiltinRuntimeCapability,
  LearningPracticalWorkspaceDto,
  LearningRuntimePresetDto,
} from "@/lib/bindings";
import { getErrorMessage } from '@/lib/errorUtils';

const presetOrder = ["csharp", "rust", "node", "python"] as const;
const presetActionNames: Record<(typeof presetOrder)[number], string> = {
  csharp: "C#",
  rust: "Rust",
  node: "React & TypeScript",
  python: "Python",
};
const dockerDocsUrl = "https://docs.docker.com/desktop/";




function presetLabel(preset: LearningRuntimePresetDto) {
  return presetActionNames[preset.id] ?? preset.name;
}

type SetupRequest = {
  operationId: string;
  programId: string;
  profileId: string;
  preset: LearningRuntimePresetDto["id"];
  engine: LearningContainerEngine;
};

/** One environment on one engine: the identity a retry of its setup keeps. */
const setupKey = (request: Pick<SetupRequest, "programId" | "preset" | "engine">) =>
  `${request.programId}:${request.preset}:${request.engine}`;

export function RuntimeSetupPanel({
  programId,
  workspace,
  onWorkspace,
  openRequest = 0,
}: {
  programId: string;
  workspace: LearningPracticalWorkspaceDto;
  onWorkspace?: (workspace: LearningPracticalWorkspaceDto) => void;
  openRequest?: number;
}) {
  const api = useApi();
  const client = useQueryClient();
  const [expanded, setExpanded] = useState(false);
  const [engine, setEngine] = useState<LearningContainerEngine>("docker");
  const [setupError, setSetupError] = useState<string | null>(null);
  const requestIds = useRef(
    new Map<string, Pick<SetupRequest, "operationId" | "profileId">>(),
  );
  const toggleRef = useRef<HTMLButtonElement | null>(null);
  const previousExpanded = useRef(expanded);
  const latestProgramId = useRef(programId);
  latestProgramId.current = programId;
  const capabilities = workspace.runtimeCapabilities;
  const builtinRuntimes = workspace.builtinRuntimes ?? [];
  const readyBuiltinCount = builtinRuntimes.filter(
    (runtime) => runtime.available,
  ).length;
  const enabledProfileCount = workspace.runtimeProfiles.filter(
    (profile) => profile.enabled,
  ).length;
  const availableEngines = capabilities
    .filter((capability) => capability.available)
    .map((capability) => capability.engine);
  const selectedEngine = availableEngines.includes(engine)
    ? engine
    : (availableEngines[0] ?? engine);

  useEffect(() => {
    if (openRequest > 0) setExpanded(true);
  }, [openRequest]);

  useEffect(() => {
    if (!previousExpanded.current && expanded) {
      toggleRef.current?.focus();
    }
    previousExpanded.current = expanded;
  }, [expanded]);

  const catalog = useQuery({
    queryKey: LEARNING_RUNTIME_CATALOG_KEY,
    queryFn: async () => unwrap(await api.getLearningRuntimeCatalog()),
    staleTime: 5 * 60_000,
    retry: false,
  });

  const prepare = useMutation({
    retry: false,
    mutationFn: async (request: SetupRequest) =>
      unwrap(await api.prepareLearningRuntimePreset(request)),
    onSuccess: async (nextWorkspace, request) => {
      // Done: setting this environment up again is a new request.
      requestIds.current.delete(setupKey(request));
      if (request.programId === latestProgramId.current) {
        setSetupError(null);
        onWorkspace?.(nextWorkspace);
      }
      client.setQueryData(workspaceKey(request.programId), nextWorkspace);
      await client.invalidateQueries({ queryKey: workspaceKey(request.programId) });
    },
    onError: (error, request) => {
      if (request.programId === latestProgramId.current) {
        setSetupError(getErrorMessage(error));
      }
    },
  });

  const refreshAvailability = useMutation({
    retry: false,
    mutationFn: async (request: { programId: string }) =>
      unwrap(await api.getLearningPracticalWorkspace(request.programId)),
    onSuccess: (nextWorkspace, request) => {
      client.setQueryData(workspaceKey(request.programId), nextWorkspace);
      if (request.programId === latestProgramId.current) {
        onWorkspace?.(nextWorkspace);
      }
    },
  });

  const orderedPresets = [...(catalog.data ?? [])].sort((left, right) => {
    const leftIndex = presetOrder.indexOf(
      left.id as (typeof presetOrder)[number],
    );
    const rightIndex = presetOrder.indexOf(
      right.id as (typeof presetOrder)[number],
    );
    return (
      (leftIndex < 0 ? presetOrder.length : leftIndex) -
      (rightIndex < 0 ? presetOrder.length : rightIndex)
    );
  });
  const docker = capabilities.find(
    (capability) => capability.engine === "docker",
  );
  const podman = capabilities.find(
    (capability) => capability.engine === "podman",
  );

  const setupPreset = (preset: LearningRuntimePresetDto) => {
    const key = setupKey({ programId, preset: preset.id, engine: selectedEngine });
    let ids = requestIds.current.get(key);
    if (!ids) {
      ids = { operationId: newId(), profileId: newId() };
      requestIds.current.set(key, ids);
    }
    setSetupError(null);
    // A failed setup keeps both identifiers, so retrying it is idempotent.
    prepare.mutate({ ...ids, programId, preset: preset.id, engine: selectedEngine });
  };

  return (
    <section
      id="learning-runtime-setup"
      className="rounded-xl border border-border-subtle bg-surface p-4 outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
      aria-labelledby="runtime-setup-title"
    >
      <button
        ref={toggleRef}
        type="button"
        aria-expanded={expanded}
        aria-controls="runtime-setup-content"
        onClick={() => setExpanded((value) => !value)}
        className="flex w-full flex-wrap items-center gap-3 text-left"
      >
        <span className="grid h-8 w-8 shrink-0 place-items-center rounded-lg bg-accent-muted text-accent">
          <Code2 size={15} />
        </span>
        <span className="min-w-40 flex-1">
          <span
            id="runtime-setup-title"
            className="block text-xxs font-semibold uppercase tracking-[.14em] text-accent"
          >
            Execution environments
          </span>
          <span className="mt-0.5 block text-xs leading-5 text-text-secondary">
            Python and JavaScript are included. Add C#, Rust, or React when you need them.
          </span>
        </span>
        <span className="rounded-md bg-surface-sunken px-2.5 py-1 text-xs text-text-muted">
          {readyBuiltinCount} included · {enabledProfileCount} prepared
        </span>
        <ChevronDown
          size={15}
          className={`shrink-0 text-text-muted transition-transform ${expanded ? "rotate-180" : ""}`}
        />
      </button>

      {expanded && (
        <div
          id="runtime-setup-content"
          className="mt-4 space-y-4 border-t border-border pt-4"
        >
          <div>
            <div className="text-xs font-semibold uppercase tracking-[.12em] text-text-muted">
              Included with Lattice
            </div>
            <div className="mt-2 grid gap-2 sm:grid-cols-2">
              {(["javascript", "python"] as const).map((runtimeId) => {
                const runtime: LearningBuiltinRuntimeCapability | undefined =
                  builtinRuntimes.find(
                    (candidate) => candidate.id === runtimeId,
                  );
                const label =
                  runtimeId === "javascript" ? "JavaScript" : "Python";
                return (
                  <div
                    key={runtimeId}
                    className="rounded-xl border border-border bg-bg/45 p-3"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <h3 className="text-sm font-medium text-text-primary">
                        {runtime?.name ?? label}
                      </h3>
                      <span
                        className={`text-xs ${runtime?.available ? "text-success-fg" : "text-text-muted"}`}
                      >
                        {runtime?.available ? "Ready" : "Unavailable"}
                      </span>
                    </div>
                    <p className="mt-1 text-xs leading-4 text-text-muted">
                      {runtime?.description ??
                        "Available inside Lattice for supported practice activities."}
                    </p>
                    {!runtime?.available && runtime?.reason && (
                      <p className="mt-1 text-xs leading-4 text-text-muted">
                        {runtime.reason}
                      </p>
                    )}
                  </div>
                );
              })}
            </div>
          </div>

          <div className="rounded-xl border border-border bg-bg/50 p-3">
            <div className="flex items-center gap-2 text-xs font-semibold uppercase tracking-[.12em] text-text-muted">
              <ShieldCheck size={13} /> Container runtime
              <button
                type="button"
                disabled={refreshAvailability.isPending}
                onClick={() => refreshAvailability.mutate({ programId })}
                className="ml-auto inline-flex items-center gap-1 rounded-full border border-border px-2 py-1 text-xs font-medium normal-case tracking-normal text-text-secondary disabled:opacity-50"
              >
                <RefreshCw
                  size={10}
                  className={
                    refreshAvailability.isPending ? "animate-spin" : ""
                  }
                />
                {refreshAvailability.isPending
                  ? "Checking…"
                  : "Refresh availability"}
              </button>
            </div>
            {capabilities.length === 0 ? (
              <p className="mt-2 text-xs leading-5 text-text-muted">
                Runtime availability has not been reported by this device.
              </p>
            ) : (
              <div className="mt-2 grid gap-2 sm:grid-cols-2">
                {capabilities.map((capability) => (
                  <div
                    key={capability.engine}
                    className="rounded-lg bg-surface px-3 py-2"
                  >
                    <div className="flex items-center justify-between gap-2 text-xs">
                      <span className="capitalize text-text-secondary">
                        {capability.engine}
                      </span>
                      <span
                        className={
                          capability.available
                            ? "text-success-fg"
                            : "text-text-muted"
                        }
                      >
                        {capability.available ? "Available" : "Not found"}
                      </span>
                    </div>
                    {capability.version && (
                      <p className="mt-1 text-xs text-text-muted">
                        {capability.version}
                      </p>
                    )}
                    {capability.reason && (
                      <p className="mt-1 text-xs leading-4 text-text-muted">
                        {capability.reason}
                      </p>
                    )}
                  </div>
                ))}
              </div>
            )}
            {docker && !docker.available && (
              <p className="mt-3 text-xs leading-4 text-text-muted">
                C#, Rust, and React projects use Docker or Podman.{" "}
                <a
                  href={dockerDocsUrl}
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex items-center gap-1 font-medium text-accent hover:underline"
                >
                  Docker Desktop setup <ExternalLink size={10} />
                </a>
              </p>
            )}
            {!docker && !podman && (
              <p className="mt-3 text-xs leading-4 text-text-muted">
                Install Docker Desktop to prepare local code environments.{" "}
                <a
                  href={dockerDocsUrl}
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex items-center gap-1 font-medium text-accent hover:underline"
                >
                  Read Docker setup instructions <ExternalLink size={10} />
                </a>
              </p>
            )}
          </div>

          {workspace.runtimeProfiles.length > 0 && (
            <div>
              <h3 className="text-xs font-semibold uppercase tracking-[.12em] text-text-muted">
                Prepared profiles
              </h3>
              <ul className="mt-2 space-y-2">
                {workspace.runtimeProfiles.map((profile) => (
                  <li
                    key={profile.id}
                    className="flex items-center gap-2 rounded-lg border border-border bg-bg px-3 py-2"
                  >
                    <span
                      className={`grid h-6 w-6 place-items-center rounded-full ${profile.enabled ? "bg-success-muted text-success-fg" : "bg-warning-muted text-warning-fg"}`}
                    >
                      {profile.enabled ? (
                        <Check size={12} />
                      ) : (
                        <ShieldCheck size={12} />
                      )}
                    </span>
                    <span className="min-w-0 flex-1 truncate text-xs text-text-primary">
                      {profile.name}
                    </span>
                    <span className="text-xs capitalize text-text-muted">
                      {profile.engine}
                    </span>
                    <span
                      className={`text-xs ${profile.enabled ? "text-success-fg" : "text-text-muted"}`}
                    >
                      {profile.enabled ? "Ready" : "Disabled"}
                    </span>
                  </li>
                ))}
              </ul>
            </div>
          )}

          {catalog.isLoading && (
            <p role="status" className="text-xs text-text-muted">
              <LoaderCircle size={13} className="mr-1 inline animate-spin" />
              Loading available environments…
            </p>
          )}
          {catalog.isError && (
            <div className="rounded-lg border border-danger-muted bg-danger-muted p-3">
              <p role="alert" className="text-xs leading-5 text-danger-fg">
                {getErrorMessage(catalog.error)}
              </p>
              <button
                type="button"
                onClick={() => void catalog.refetch()}
                className="mt-2 rounded-full border border-border px-3 py-1.5 text-xs font-medium text-text-secondary"
              >
                Retry loading environments
              </button>
            </div>
          )}
          {catalog.isSuccess && orderedPresets.length === 0 && (
            <p className="rounded-lg bg-bg p-3 text-xs leading-5 text-text-muted">
              No language environments are available right now.
            </p>
          )}
          {catalog.isSuccess && orderedPresets.length > 0 && (
            <>
              {availableEngines.length > 1 && (
                <label className="block text-xs font-medium text-text-secondary">
                  Use local engine
                  <select
                    value={selectedEngine}
                    onChange={(event) =>
                      setEngine(event.target.value as LearningContainerEngine)
                    }
                    className="mt-1 block w-full rounded-lg border border-border bg-bg px-3 py-2 text-xs"
                  >
                    {availableEngines.map((availableEngine) => (
                      <option key={availableEngine} value={availableEngine}>
                        {availableEngine === "docker" ? "Docker" : "Podman"}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
                {orderedPresets.map((preset) => {
                  const label = presetLabel(preset);
                  const matchingProfile = workspace.runtimeProfiles.find(
                    (profile) =>
                      profile.enabled &&
                      profile.engine === selectedEngine &&
                      profile.command.length === preset.command.length &&
                      profile.command.every((part, index) => part === preset.command[index]),
                  );
                  const busy =
                    prepare.isPending &&
                    prepare.variables?.preset === preset.id;
                  return (
                    <article
                      key={preset.id}
                      className="flex min-w-0 flex-col rounded-xl border border-border bg-bg/45 p-3"
                    >
                      <h3 className="text-sm font-medium text-text-primary">
                        {preset.name || label}
                      </h3>
                      <p className="mt-1 min-h-10 text-xs leading-4 text-text-muted">
                        {preset.description}
                      </p>
                      {matchingProfile ? (
                        <div className="mt-3 inline-flex items-center gap-1.5 text-xs font-medium text-success-fg">
                          <Check size={12} /> Environment ready
                        </div>
                      ) : (
                        <button
                          type="button"
                          disabled={
                            !availableEngines.length || prepare.isPending
                          }
                          onClick={() => setupPreset(preset)}
                          className="mt-3 inline-flex h-8 w-fit items-center gap-1.5 rounded-lg bg-action px-3 text-xs font-medium text-action-fg shadow-action hover:bg-action-hover disabled:opacity-45"
                        >
                          {busy && (
                            <LoaderCircle size={12} className="animate-spin" />
                          )}
                          {busy ? "Setting up…" : `Set up ${label}`}
                        </button>
                      )}
                    </article>
                  );
                })}
              </div>
            </>
          )}
          {setupError && (
            <p
              role="alert"
              className="rounded-lg bg-danger-muted p-3 text-xs leading-5 text-danger-fg"
            >
              {setupError}{" "}
              <button
                type="button"
                onClick={() => {
                  const request = prepare.variables;
                  if (request) prepare.mutate(request);
                }}
                className="ml-1 font-semibold underline"
              >
                Retry setup
              </button>
            </p>
          )}
          {refreshAvailability.error && (
            <p role="alert" className="text-xs text-danger-fg">
              {getErrorMessage(refreshAvailability.error)}
            </p>
          )}
          {!availableEngines.length && catalog.isSuccess && (
            <p className="rounded-lg bg-warning-muted p-3 text-xs leading-4 text-text-secondary">
              Start Docker Desktop or another supported local container engine
              to prepare these environments.
            </p>
          )}
        </div>
      )}
    </section>
  );
}
