import { useCallback, useEffect, useState } from 'react';

import { newId } from '@/lib/api';
import { clearDraft, useDraft } from '@/shared/drafts/drafts';

import {
  diffDocument,
  draftOf,
  structuredCloneJson,
  writePointer,
  type DraftState,
} from './diffDocument';

import type { ContentRef, EditableContent, JsonValue } from './types';

export type SessionState = {
  opened: EditableContent;
  draft: DraftState;
  editId: string | null;
  conflict: boolean;
};

type StoredDraftPayload = {
  revision: string;
  draft: DraftState;
  editId: string | null;
};

function encodeStoredDraft(payload: StoredDraftPayload): string {
  return JSON.stringify(payload);
}

function parseStoredDraft(raw: string): StoredDraftPayload | null {
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<StoredDraftPayload>;
    if (
      parsed
      && typeof parsed.revision === 'string'
      && parsed.draft
      && typeof parsed.draft === 'object'
    ) {
      return {
        revision: parsed.revision,
        draft: parsed.draft,
        editId: typeof parsed.editId === 'string' ? parsed.editId : null,
      };
    }
  } catch {
    return null;
  }
  return null;
}

/**
 * Owns editor session state and its persisted local draft: restores a saved
 * draft (marking conflicts when the backend revision moved), seeds initial
 * values when opened with a pre-fill, and writes/clears drafts through one codec.
 */
export function useStoredDraft({
  content,
  openedData,
  initialValues,
}: {
  content: ContentRef;
  openedData: EditableContent | undefined;
  initialValues?: Record<string, JsonValue>;
}) {
  const draftKey = `edit:${content.kind}:${content.key}`;
  const [storedDraftRaw, setStoredDraftRaw] = useDraft(draftKey);
  const [session, setSession] = useState<SessionState | null>(null);

  useEffect(() => {
    if (session !== null || !openedData) return;
    const opened = openedData;

    if (initialValues && Object.keys(initialValues).length > 0) {
      const baseDoc = structuredCloneJson(opened.document);
      const docObj = baseDoc !== null && typeof baseDoc === 'object' && !Array.isArray(baseDoc)
        ? (baseDoc as Record<string, JsonValue>)
        : {};
      for (const [path, value] of Object.entries(initialValues)) {
        writePointer(docObj, path, value);
      }
      const nextDraft = draftOf(opened.form, docObj);
      const ops = diffDocument(opened.form, opened.document, nextDraft);
      const nextEditId = ops.length > 0 ? newId() : null;
      if (nextEditId) {
        setStoredDraftRaw(encodeStoredDraft({ revision: opened.revision, draft: nextDraft, editId: nextEditId }));
      }
      setSession({ opened, draft: nextDraft, editId: nextEditId, conflict: false });
      return;
    }

    const stored = parseStoredDraft(storedDraftRaw);
    if (stored) {
      setSession({
        opened,
        draft: stored.draft,
        editId: stored.editId,
        conflict: stored.revision !== opened.revision,
      });
      return;
    }

    if (storedDraftRaw) clearDraft(draftKey);
    setSession({
      opened,
      draft: draftOf(opened.form, opened.document),
      editId: null,
      conflict: false,
    });
  }, [draftKey, initialValues, openedData, session, setStoredDraftRaw, storedDraftRaw]);

  const persistSessionDraft = useCallback(
    (target: Pick<SessionState, 'opened' | 'draft' | 'editId'>) => {
      setStoredDraftRaw(
        encodeStoredDraft({
          revision: target.opened.revision,
          draft: target.draft,
          editId: target.editId,
        }),
      );
    },
    [setStoredDraftRaw],
  );

  const clearStoredDraft = useCallback(() => {
    clearDraft(draftKey);
  }, [draftKey]);

  const updateDraft = useCallback(
    (updater: (draft: DraftState) => DraftState) => {
      setSession((prev) => {
        if (!prev) return prev;
        const nextDraft = updater(prev.draft);
        const nextOps = diffDocument(prev.opened.form, prev.opened.document, nextDraft);
        const nextEditId = nextOps.length > 0 ? (prev.editId ?? newId()) : prev.editId;
        persistSessionDraft({ opened: prev.opened, draft: nextDraft, editId: nextEditId });
        return { ...prev, draft: nextDraft, editId: nextEditId };
      });
    },
    [persistSessionDraft],
  );

  const resetToOpened = useCallback(() => {
    clearDraft(draftKey);
    setSession((prev) =>
      prev
        ? {
            opened: prev.opened,
            draft: draftOf(prev.opened.form, prev.opened.document),
            editId: null,
            conflict: false,
          }
        : prev,
    );
  }, [draftKey]);

  return {
    session,
    setSession,
    updateDraft,
    persistSessionDraft,
    clearStoredDraft,
    resetToOpened,
  };
}
