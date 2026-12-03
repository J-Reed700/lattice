import { useCallback, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';

import { useQuery, useQueryClient } from '@tanstack/react-query';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs';
import { isConflict, newId } from '@/lib/api';
import { getErrorMessage } from '@/lib/errorUtils';
import { toast } from '@/stores/toastStore';

import {
  applyContentEdit,
  contentEditKeys,
  invalidateAfterEdit,
  openContentEdit,
  revertContentEdit,
} from './api';
import { ConflictView } from './ConflictView';
import {
  diffDocument,
  rebased,
  type DraftMember,
  type DraftState,
} from './diffDocument';
import { EditHistory } from './EditHistory';
import { closeEditor, openEditor, useEditorStore, type EditorRequest } from './editorStore';
import { FieldControl, hasInvalidNumberField } from './fields/FieldControl';
import { useAim } from './useAim';
import { usePreview } from './usePreview';
import { useStoredDraft } from './useStoredDraft';

import type {
  ContentEditOutcome,
  ContentEditRequest,
  EditableContent,
} from './types';

interface ContentEditorDialogProps {
  request: EditorRequest;
  onScheduleReturnFocus: (element: HTMLElement | null) => void;
}

function ContentEditorDialog({ request, onScheduleReturnFocus }: ContentEditorDialogProps) {
  const queryClient = useQueryClient();
  const { content } = request.address;
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [lastFailedRequest, setLastFailedRequest] = useState<ContentEditRequest | null>(null);

  const formRef = useRef<HTMLFormElement>(null);
  const controlRefs = useRef<Map<string, HTMLElement>>(new Map());

  const registerControl = useCallback((path: string, element: HTMLElement | null) => {
    if (element) controlRefs.current.set(path, element);
    else controlRefs.current.delete(path);
  }, []);

  const openQuery = useQuery({
    queryKey: contentEditKeys.open(content),
    queryFn: () => openContentEdit(content),
    staleTime: 0,
    gcTime: 0,
  });

  const {
    session,
    setSession,
    updateDraft: applyDraftUpdate,
    persistSessionDraft,
    clearStoredDraft,
    resetToOpened,
  } = useStoredDraft({
    content,
    openedData: openQuery.data,
    initialValues: request.options.initialValues,
  });

  const appliedFragmentRef = useAim({
    session,
    targetPath: request.address.path,
    fragment: request.address.fragment,
    aim: request.options.aim,
    formRef,
    controlRefs,
  });

  const ops = useMemo(
    () => (session ? diffDocument(session.opened.form, session.opened.document, session.draft) : []),
    [session],
  );
  const opsSignature = useMemo(() => JSON.stringify(ops), [ops]);

  const buildEditRequest = useCallback(
    (opened: EditableContent, nextOps: typeof ops, editId: string): ContentEditRequest => ({
      editId,
      content,
      expectedRevision: opened.revision,
      ops: nextOps,
      source: request.options.editSource ?? { type: 'learner' },
      target: request.address.path
        ? { content, path: request.address.path, fragment: appliedFragmentRef.current }
        : null,
    }),
    [appliedFragmentRef, content, request.address.path, request.options.editSource],
  );

  const handlePreviewConflict = useCallback(
    (latest: EditableContent) => {
      setSession((prev) => (prev ? { ...prev, opened: latest, conflict: true } : prev));
    },
    [setSession],
  );

  const preview = usePreview({
    content,
    session,
    ops,
    opsSignature,
    buildEditRequest,
    onConflict: handlePreviewConflict,
  });

  const handleUndoOutcome = useCallback(
    async (outcome: ContentEditOutcome) => {
      try {
        const reverted = await revertContentEdit({
          revertId: newId(),
          editId: outcome.editId,
          expectedRevision: outcome.revision,
          andLater: false,
        });
        await invalidateAfterEdit(reverted, queryClient);
        toast.success('Undone.');
      } catch (error) {
        toast.error(getErrorMessage(error));
      }
    },
    [queryClient],
  );

  const finishSave = useCallback(
    async (outcome: ContentEditOutcome) => {
      clearStoredDraft();
      onScheduleReturnFocus(request.options.returnFocusTo ?? null);
      closeEditor();
      await invalidateAfterEdit(outcome, queryClient);
      toast.success('Saved.', {
        action: {
          label: 'Undo',
          onClick: () => {
            void handleUndoOutcome(outcome);
          },
        },
      });
    },
    [clearStoredDraft, handleUndoOutcome, onScheduleReturnFocus, queryClient, request.options.returnFocusTo],
  );

  const sendApplyRequest = async (editRequest: ContentEditRequest) => {
    setSaving(true);
    setSaveError(null);
    setLastFailedRequest(null);
    try {
      const outcome = await applyContentEdit(editRequest);
      await finishSave(outcome);
    } catch (error) {
      if (isConflict(error)) {
        try {
          const latest = await openContentEdit(content);
          setSession((prev) => (prev ? { ...prev, opened: latest, conflict: true } : prev));
        } catch (refreshError) {
          setSaveError(getErrorMessage(refreshError));
        }
      } else {
        setLastFailedRequest(editRequest);
        setSaveError(getErrorMessage(error));
      }
    } finally {
      setSaving(false);
    }
  };

  const updateDraft = (updater: (draft: DraftState) => DraftState) => {
    setSaveError(null);
    setLastFailedRequest(null);
    applyDraftUpdate(updater);
  };

  const handleCancel = () => {
    if (!session || ops.length === 0) {
      clearStoredDraft();
    } else {
      persistSessionDraft(session);
    }
    onScheduleReturnFocus(request.options.returnFocusTo ?? null);
    closeEditor();
  };

  const handleDiscard = () => {
    clearStoredDraft();
    onScheduleReturnFocus(request.options.returnFocusTo ?? null);
    closeEditor();
  };

  const handleSave = () => {
    if (!session || ops.length === 0) return;
    const activeEditId = session.editId ?? newId();
    if (!session.editId) {
      setSession((prev) => (prev ? { ...prev, editId: activeEditId } : prev));
    }
    void sendApplyRequest(buildEditRequest(session.opened, ops, activeEditId));
  };

  const handleSaveOver = () => {
    if (!session) return;
    const nextDraft = rebased(session.opened.form, session.opened.document, session.draft);
    const nextOps = diffDocument(session.opened.form, session.opened.document, nextDraft);
    void sendApplyRequest(buildEditRequest(session.opened, nextOps, newId()));
  };

  const dialogTitle = session?.opened.label ?? openQuery.data?.label ?? 'Edit';
  const isNotNow = session?.opened.editable.state === 'not_now';
  const hasInvalidNumber = session ? hasInvalidNumberField(session.opened.form, session.draft) : false;
  const globalProblems = (preview?.problems ?? []).filter((problem) => problem.path === null);
  const consequences = preview?.consequences ?? [];
  const saveDisabled =
    ops.length === 0
    || (preview?.problems.length ?? 0) > 0
    || hasInvalidNumber
    || saving;

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) handleCancel();
      }}
    >
      <DialogContent
        className="max-h-[85vh] max-w-3xl overflow-y-auto"
        onOpenAutoFocus={(event) => {
          if (session && !session.conflict) event.preventDefault();
        }}
      >
        <DialogHeader>
          <DialogTitle>{dialogTitle}</DialogTitle>
        </DialogHeader>

        {openQuery.isLoading && (
          <p className="text-ui text-[hsl(var(--text-secondary))]">Opening…</p>
        )}

        {openQuery.isError && !session && (
          <div className="space-y-4">
            <p role="alert" className="text-ui text-[hsl(var(--danger-fg))]">
              {getErrorMessage(openQuery.error)}
            </p>
            <div className="flex justify-end">
              <Button type="button" variant="outline" onClick={handleCancel}>
                Close
              </Button>
            </div>
          </div>
        )}

        {session && (
          <Tabs defaultValue="edit">
            <TabsList>
              <TabsTrigger value="edit">Edit</TabsTrigger>
              <TabsTrigger value="history">History</TabsTrigger>
            </TabsList>

            <TabsContent value="edit" className="mt-4">
              {session.conflict ? (
                <ConflictView
                  current={session.opened}
                  draft={session.draft}
                  saving={saving}
                  error={saveError}
                  onSaveOver={handleSaveOver}
                  onDiscard={() => {
                    setSaveError(null);
                    setLastFailedRequest(null);
                    resetToOpened();
                  }}
                />
              ) : (
                <form
                  ref={formRef}
                  className="space-y-4"
                  onSubmit={(event) => {
                    event.preventDefault();
                    if (!isNotNow && !saveDisabled) handleSave();
                  }}
                >
                  {session.opened.notes.length > 0 && (
                    <ul className="space-y-1 rounded-md border border-[hsl(var(--border-subtle))] bg-[hsl(var(--surface-sunken))] p-3 text-xs text-[hsl(var(--text-secondary))]">
                      {session.opened.notes.map((note, index) => (
                        <li key={`${index}:${note}`}>{note}</li>
                      ))}
                    </ul>
                  )}

                  {session.opened.form.map((field) => (
                    <FieldControl
                      key={field.path}
                      field={field}
                      fullPath={field.path}
                      value={session.draft.values[field.path] ?? null}
                      draftMembers={field.type === 'list' ? (session.draft.lists[field.path] ?? []) : undefined}
                      onChangeValue={(nextValue) => {
                        updateDraft((draft) => ({
                          ...draft,
                          values: { ...draft.values, [field.path]: nextValue },
                        }));
                      }}
                      onChangeList={(nextMembers: DraftMember[]) => {
                        updateDraft((draft) => ({
                          ...draft,
                          lists: { ...draft.lists, [field.path]: nextMembers },
                        }));
                      }}
                      readOnly={Boolean(isNotNow)}
                      editedPaths={session.opened.editedPaths}
                      problems={preview?.problems ?? []}
                      notices={preview?.notices ?? []}
                      registerControl={registerControl}
                    />
                  ))}

                  {globalProblems.length > 0 && (
                    <div role="alert" className="space-y-1 text-xs text-[hsl(var(--danger-fg))]">
                      {globalProblems.map((problem, index) => (
                        <p key={`${index}:${problem.message}`}>{problem.message}</p>
                      ))}
                    </div>
                  )}

                  {consequences.length > 0 && (
                    <div className="space-y-2 rounded-md border border-[hsl(var(--border-subtle))] bg-[hsl(var(--surface-sunken))] p-3 text-xs">
                      {consequences.map((consequence) => (
                        <div key={consequence.code} className="space-y-1">
                          <p className="text-[hsl(var(--text-secondary))]">{consequence.message}</p>
                          {consequence.related.length > 0 && (
                            <div className="flex flex-wrap gap-2">
                              {consequence.related.map((related) => (
                                <Button
                                  key={`${related.content.kind}:${related.content.key}`}
                                  type="button"
                                  variant="outline"
                                  size="sm"
                                  onClick={() => openEditor({ content: related.content, path: null, fragment: null })}
                                >
                                  {related.label}
                                </Button>
                              ))}
                            </div>
                          )}
                        </div>
                      ))}
                    </div>
                  )}

                  {saveError && (
                    <div role="alert" className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-[hsl(var(--border-default))] bg-[hsl(var(--surface-sunken))] p-3 text-xs text-[hsl(var(--danger-fg))]">
                      <span>{saveError}</span>
                      {lastFailedRequest && (
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          disabled={saving}
                          onClick={() => {
                            void sendApplyRequest(lastFailedRequest);
                          }}
                        >
                          Try again
                        </Button>
                      )}
                    </div>
                  )}

                  <div className="flex flex-wrap items-center justify-end gap-2">
                    <Button type="button" variant="ghost" onClick={handleDiscard}>
                      Discard changes
                    </Button>
                    <Button type="button" variant="outline" onClick={handleCancel}>
                      Cancel
                    </Button>
                    {session.opened.editable.state === 'not_now' ? (
                      <span className="text-ui text-[hsl(var(--text-secondary))]">
                        {session.opened.editable.reason}
                      </span>
                    ) : (
                      <Button type="submit" disabled={saveDisabled}>
                        Save
                      </Button>
                    )}
                  </div>
                </form>
              )}
            </TabsContent>

            <TabsContent value="history" className="mt-4">
              <EditHistory content={content} form={session.opened.form} />
            </TabsContent>
          </Tabs>
        )}
      </DialogContent>
    </Dialog>
  );
}

export function ContentEditor(): ReactNode {
  const current = useEditorStore((state) => state.current);
  const pendingFocusRef = useRef<HTMLElement | null>(null);
  const lastRequestRef = useRef<EditorRequest | null>(null);
  const seqRef = useRef(0);

  if (current !== lastRequestRef.current) {
    lastRequestRef.current = current;
    if (current !== null) seqRef.current += 1;
  }

  useLayoutEffect(() => {
    if (current !== null) return;
    const target = pendingFocusRef.current;
    pendingFocusRef.current = null;
    if (target?.isConnected) target.focus();
  }, [current]);

  if (!current) return null;
  return (
    <ContentEditorDialog
      key={seqRef.current}
      request={current}
      onScheduleReturnFocus={(element) => {
        pendingFocusRef.current = element;
      }}
    />
  );
}
