import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react';

import { draftOf, fingerprintOf, responseOf, type ItemDraft } from '@/features/learning/quizzes/items/itemResponse';
import { newOperationId, useSaveQuizResponse } from '@/features/learning/quizzes/useQuizzes';
import { isConflict } from '@/lib/api';
import type { LearningAssessmentFormDto, SaveLearningAssessmentResponseRequestDto } from '@/lib/bindings';
import { registerPendingSave } from '@/lib/pendingSaves';

export type SaveState = 'saved' | 'saving' | 'unsaved' | 'error';

const DEBOUNCE_MS = 650;

function message(error: unknown) {
  return error instanceof Error ? error.message : 'Your answer could not be saved.';
}

function draftsOf(form: LearningAssessmentFormDto) {
  return Object.fromEntries(form.items.map((item) => [item.id, draftOf(item)]));
}

function confirmedOf(form: LearningAssessmentFormDto) {
  return new Map(form.items.map((item) => [item.id, fingerprintOf(item, draftOf(item))]));
}

interface FormSaveSession {
  form: LearningAssessmentFormDto;
  programId: string;
  drafts: Record<string, ItemDraft>;
  revision: number;
  status: LearningAssessmentFormDto['status'];
  confirmed: Map<string, string>;
  retry: { request: SaveLearningAssessmentResponseRequestDto; fingerprint: string } | null;
  conflict: boolean;
  flight: Promise<boolean> | null;
}

function createSession(form: LearningAssessmentFormDto, programId: string): FormSaveSession {
  return {
    form,
    programId,
    drafts: draftsOf(form),
    revision: form.revision,
    status: form.status,
    confirmed: confirmedOf(form),
    retry: null,
    conflict: false,
    flight: null,
  };
}

function hasPendingWork(session: FormSaveSession): boolean {
  if (session.status === 'submitted' || session.conflict) return false;
  if (session.retry !== null) return true;
  return session.form.items.some(
    (entry) => session.confirmed.get(entry.id) !== fingerprintOf(entry, session.drafts[entry.id] ?? draftOf(entry)),
  );
}

/**
 * Per-item autosave for an active quiz form. Each changed answer is saved once,
 * against the form's revision, with an operation id reused until it lands; the
 * app's pending-save registry flushes it before navigation.
 */
export function useQuizAutosave(form: LearningAssessmentFormDto, programId: string, reload: () => Promise<LearningAssessmentFormDto | undefined>) {
  const save = useSaveQuizResponse();
  const sessionRef = useRef<FormSaveSession | null>(null);
  if (sessionRef.current === null) {
    sessionRef.current = createSession(form, programId);
  }
  const activeSession = sessionRef.current;
  if (activeSession.form.id === form.id && activeSession.programId === programId) {
    activeSession.form = form;
  }

  const [drafts, setDrafts] = useState<Record<string, ItemDraft>>(() => activeSession.drafts);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [conflict, setConflict] = useState(false);
  const [saving, setSaving] = useState(false);
  const [, setSavedTick] = useState(0);
  const mountedRef = useRef(true);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const sendForSession = useCallback(async (
    session: FormSaveSession,
    request: SaveLearningAssessmentResponseRequestDto,
    fingerprint: string,
  ) => {
    session.retry = { request, fingerprint };
    const isCurrent = () => mountedRef.current && sessionRef.current === session;
    try {
      const saved = await save.mutateAsync(request);
      if (saved.revision !== request.expectedRevision + 1) {
        session.conflict = true;
        if (isCurrent()) {
          setConflict(true);
          setSaveError('This quiz changed elsewhere. Reload it to continue; your answers stay here.');
        }
        return false;
      }
      session.revision = saved.revision;
      session.status = saved.status;
      session.confirmed.set(request.response.itemId, fingerprint);
      session.retry = null;
      session.conflict = false;
      if (isCurrent()) {
        setSaveError(null);
        setConflict(false);
        setSavedTick((tick) => tick + 1);
      }
      return true;
    } catch (error) {
      session.conflict = isConflict(error);
      if (isCurrent()) {
        setSaveError(message(error));
        setConflict(session.conflict);
      }
      return false;
    }
  }, [save]);

  const flushSession = useCallback(async (session: FormSaveSession) => {
    if (session.status === 'submitted') return true;
    if (session.conflict) return false;
    if (session.flight) return session.flight;
    if (!hasPendingWork(session)) return true;
    const isCurrent = () => mountedRef.current && sessionRef.current === session;
    const flight = (async () => {
      while (true) {
        if (session.conflict) return false;
        // Resolve an uncertain write with its original payload before sending
        // newer edits, even if the learner has since reverted an answer.
        let pending = session.retry;
        if (!pending) {
          // Revisit every item after each save: an earlier answer can change
          // while a later one is in flight.
          const item = session.form.items.find(
            (entry) => session.confirmed.get(entry.id) !== fingerprintOf(entry, session.drafts[entry.id] ?? draftOf(entry)),
          );
          if (!item) return true;
          const draft = session.drafts[item.id] ?? draftOf(item);
          pending = {
            fingerprint: fingerprintOf(item, draft),
            request: {
              operationId: newOperationId(),
              programId: session.programId,
              formId: session.form.id,
              expectedRevision: session.revision,
              response: responseOf(item, draft),
              assistance: [],
            },
          };
        }
        if (!(await sendForSession(session, pending.request, pending.fingerprint))) return false;
      }
    })();
    session.flight = flight;
    if (isCurrent()) setSaving(true);
    try {
      return await flight;
    } finally {
      if (session.flight === flight) session.flight = null;
      if (isCurrent()) setSaving(false);
    }
  }, [sendForSession]);

  const flushSessionRef = useRef(flushSession);
  flushSessionRef.current = flushSession;

  const flush = useCallback(() => {
    clearTimer();
    return flushSessionRef.current(sessionRef.current!);
  }, [clearTimer]);

  const flushRef = useRef(flush);
  flushRef.current = flush;

  // A new immutable form is the only reason to replace the local answers;
  // flush any unsaved edits on the form being left or unmounted first.
  const ensureSessionForForm = useEffectEvent(() => {
    const current = sessionRef.current;
    if (current?.form.id !== form.id || current.programId !== programId) {
      const next = createSession(form, programId);
      sessionRef.current = next;
      setDrafts(next.drafts);
      setConflict(false);
      setSaveError(null);
      setSaving(false);
      return next;
    }
    return current;
  });

  useEffect(() => {
    const session = ensureSessionForForm();
    return () => {
      clearTimer();
      if (hasPendingWork(session)) {
        void flushSessionRef.current(session);
      }
    };
  }, [form.id, programId, clearTimer]);

  useEffect(() => registerPendingSave(() => flushRef.current()), [form.id]);

  useEffect(() => {
    if (form.status === 'submitted') return;
    clearTimer();
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      void flushRef.current();
    }, DEBOUNCE_MS);
    return clearTimer;
  }, [drafts, form.status, form.id, clearTimer]);

  const update = useCallback((itemId: string, patch: Partial<ItemDraft>) => {
    const session = sessionRef.current!;
    const current = session.drafts;
    const next = { ...current, [itemId]: { ...current[itemId], ...patch } };
    session.drafts = next;
    setDrafts(next);
  }, []);

  const retry = useCallback(() => flushRef.current(), []);

  /** After a conflict: take the saved revision, keep the learner's answers, and save them again. */
  const reloadKeepingAnswers = useCallback(async () => {
    const fresh = await reload();
    if (!fresh) return;
    const session = sessionRef.current!;
    if (session.form.id !== fresh.id) return;
    session.form = fresh;
    session.revision = fresh.revision;
    session.status = fresh.status;
    session.confirmed = confirmedOf(fresh);
    session.retry = null;
    session.conflict = false;
    setConflict(false);
    setSaveError(null);
    await flushRef.current();
  }, [reload]);

  const currentSession = sessionRef.current!;
  const isCurrentSession = currentSession.form.id === form.id && currentSession.programId === programId;
  const isSaving = isCurrentSession && (saving || currentSession.flight !== null);
  const unsaved =
    isCurrentSession &&
    form.items.some((item) => currentSession.confirmed.get(item.id) !== fingerprintOf(item, drafts[item.id] ?? draftOf(item)));
  const state: SaveState = saveError ? 'error' : isSaving ? 'saving' : unsaved ? 'unsaved' : 'saved';
  return {
    drafts,
    update,
    flush,
    retry,
    reloadKeepingAnswers,
    state,
    saveError,
    conflict,
    revision: () => sessionRef.current!.revision,
    status: () => sessionRef.current!.status,
  };
}
